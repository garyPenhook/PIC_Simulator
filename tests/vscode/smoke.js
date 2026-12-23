'use strict';
// Run inside VS Code with --extensionTestsPath pointing to this file.
const vscode = require('vscode');
const assert = require('assert');
const fs = require('fs');
const path = require('path');
const { execFileSync } = require('child_process');

exports.run = async function () {
    const root = path.resolve(__dirname, '../..');
    const folder = vscode.workspace.workspaceFolders[0];
    const directory = folder.uri.fsPath;
    await vscode.workspace.getConfiguration('basilSim', folder.uri).update(
        'adapterPath', path.join(root, 'target/release/basil-sim-dap'),
        vscode.ConfigurationTarget.Workspace);
    const events = [];
    const set = [];
    const tracker = vscode.debug.registerDebugAdapterTrackerFactory('basil-sim', {
        createDebugAdapterTracker() {
            return { onDidSendMessage(m) {
                if (m.type === 'event') events.push(m);
                if (m.type === 'response' && m.command === 'setBreakpoints') set.push(m.body.breakpoints);
            } };
        }
    });
    async function stopped() {
        const deadline = Date.now() + 15000;
        while (Date.now() < deadline) {
            const index = events.findIndex(m => m.event === 'stopped');
            if (index >= 0) return events.splice(index, 1)[0].body;
            await new Promise(resolve => setTimeout(resolve, 25));
        }
        throw new Error('Timed out waiting for stopped event');
    }
    try {
        for (const part of ['18F27Q10', '16F17146']) {
            events.length = 0;
            const source = path.join(directory, `${part}.bas`);
            const program = path.join(directory, `${part}.hex`);
            const text = `Program Dap
Device = ${part}
Clock = ${part.startsWith('16') ? 32 : 64}
Config FEXTOSC = OFF, RSTOSC = HFINTOSC_${part.startsWith('16') ? 32 : 64}MHZ, WDTE = OFF, LVP = ON
Dim value As Byte
Sub AddOne()
    value = value + 1
End Sub
value = 1
AddOne()
value = value + 1
`;
            const build = () => execFileSync(path.resolve(root, '../Basic_Compiler/target/release/basil'),
                ['-g', '-O0', '--keep-vars', source, '-o', program]);
            fs.writeFileSync(source, text);
            build();
            // as a click into the margin sets it: refused in a language no extension has enabled for breakpoints
            const editor = await vscode.window.showTextDocument(await vscode.workspace.openTextDocument(source));
            editor.selection = new vscode.Selection(9, 0, 9, 0);
            await vscode.commands.executeCommand('editor.debug.action.toggleBreakpoint');
            for (let n = 0; n < 200 && !vscode.debug.breakpoints.length; n++) await new Promise(resolve => setTimeout(resolve, 25));
            const breakpoint = vscode.debug.breakpoints[0];
            assert(breakpoint, `no breakpoint could be set in a file of language ${editor.document.languageId}`);
            assert(await vscode.debug.startDebugging(folder, {
                type: 'basil-sim', request: 'launch', name: `Smoke ${part}`,
                program, device: part, stopOnEntry: true
            }));
            assert.strictEqual((await stopped()).reason, 'entry');
            let session = vscode.debug.activeDebugSession;
            assert(session);
            // Restart as the button does it: the editor launches again
            const restart = async () => {
                await vscode.commands.executeCommand('workbench.action.debug.restart');
                assert.strictEqual((await stopped()).reason, 'entry');
                session = vscode.debug.activeDebugSession;
            };
            await session.customRequest('continue', { threadId: 1 });
            assert.strictEqual((await stopped()).reason, 'breakpoint');
            let frames = (await session.customRequest('stackTrace', { threadId: 1 })).stackFrames;
            assert.strictEqual(frames[0].line, 10);
            const scopes = (await session.customRequest('scopes', { frameId: frames[0].id })).scopes;
            const variables = await session.customRequest('variables', {
                variablesReference: scopes[1].variablesReference
            });
            assert(variables.variables.some(v => v.value.split(' ')[0] === '1'));
            // the registers, by peripheral: a latch bit is set and seen in Watch
            assert.deepStrictEqual([scopes[2].name, scopes[2].presentationHint], ['Registers', 'registers']);
            const lines = async r => (await session.customRequest('variables', { variablesReference: r })).variables;
            const port = (await lines(scopes[2].variablesReference)).find(v => v.name === 'Port C').variablesReference;
            const latch = (await lines(port)).find(v => v.name === 'LATC').variablesReference;
            await session.customRequest('setVariable', { variablesReference: latch, name: 'LATC3', value: '1' });
            assert.strictEqual((await lines(port)).find(v => v.name === 'LATC').value, '0x08 LATC3');
            assert.strictEqual((await session.customRequest('evaluate', { expression: 'LATC.LATC3' })).result, '1');
            await session.customRequest('setVariable', { variablesReference: port, name: 'LATC', value: '0' });
            await session.customRequest('stepIn', { threadId: 1 });
            await stopped();
            frames = (await session.customRequest('stackTrace', { threadId: 1 })).stackFrames;
            assert(frames.length >= 2);
            await session.customRequest('stepOut', { threadId: 1 });
            await stopped();
            assert.strictEqual((await session.customRequest('evaluate', { expression: 'value' })).result.split(' ')[0], '2');
            // a program built meanwhile is the one that runs, and the breakpoint is in it
            fs.writeFileSync(source, text.replace('value = 1\n', 'value = 41\n'));
            build();
            await restart();
            await session.customRequest('continue', { threadId: 1 });
            assert.strictEqual((await stopped()).reason, 'breakpoint');
            assert.strictEqual((await session.customRequest('evaluate', { expression: 'value' })).result.split(' ')[0], '41');
            fs.writeFileSync(source, text);
            build();
            await restart();
            await session.customRequest('next', { threadId: 1 });
            assert.strictEqual((await stopped()).reason, 'step');
            // the editor hands conditions and log messages to the adapter only when it says it supports them
            vscode.debug.removeBreakpoints([breakpoint]);
            const at = l => new vscode.Location(vscode.Uri.file(source), new vscode.Position(l - 1, 0));
            const conditional = [
                new vscode.SourceBreakpoint(at(10), true, undefined, undefined, 'value is {value}'),
                new vscode.SourceBreakpoint(at(11), true, 'value = 99'),
                new vscode.SourceBreakpoint(at(7), true, 'value = 1')
            ];
            set.length = 0;
            vscode.debug.addBreakpoints(conditional);
            for (let n = 0; n < 200 && !set.some(b => b.length === 3); n++) await new Promise(resolve => setTimeout(resolve, 25));
            assert(set.some(b => b.length === 3 && b.every(x => x.verified)), JSON.stringify(set));
            await restart();
            await session.customRequest('continue', { threadId: 1 });
            assert.strictEqual((await stopped()).reason, 'breakpoint');
            assert.strictEqual((await session.customRequest('stackTrace', { threadId: 1 })).stackFrames[0].line, 7);
            const printed = events.filter(m => m.event === 'output').map(m => m.body.output);
            assert.deepStrictEqual(printed, ['value is 1\n']);
            await session.customRequest('continue', { threadId: 1 });
            assert.strictEqual((await stopped()).reason, 'pause', 'the condition on line 11 does not hold: on to the halt');
            vscode.debug.removeBreakpoints(conditional);
            const ended = new Promise(resolve => {
                const subscription = vscode.debug.onDidTerminateDebugSession(s => {
                    if (s.id === session.id) { subscription.dispose(); resolve(); }
                });
            });
            const asked = Date.now();
            await vscode.debug.stopDebugging(session);
            await Promise.race([ended, new Promise((_, reject) => setTimeout(() => reject(new Error('Disconnect timed out')), 15000))]);
            assert(Date.now() - asked < 1500, `Stop took ${Date.now() - asked} ms: the editor waited for an answer`);
            vscode.debug.removeBreakpoints(vscode.debug.breakpoints);
            console.log(`PASS VS Code host ${part}: launch, breakpoint, stack, variables, registers, stepping, restart, conditions, log message, disconnect`);
            fs.appendFileSync(path.join(directory, 'smoke-results.log'), `PASS ${part}\n`);
        }
    } finally {
        tracker.dispose();
        await vscode.debug.stopDebugging();
    }
};
