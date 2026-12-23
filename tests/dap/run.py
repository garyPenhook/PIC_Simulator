#!/usr/bin/env python3
"""End-to-end DAP sessions with real compiler DWARF for both PIC cores."""
import argparse
import json
from pathlib import Path
import queue
import subprocess
import tempfile
import threading

ROOT = Path(__file__).resolve().parents[2]

class Client:
    def __init__(self, binary):
        self.p = subprocess.Popen([str(binary)], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        self.seq = 0
        self.messages = queue.Queue()
        self.pending = []
        def reader():
            try:
                while True:
                    line = self.p.stdout.readline()
                    if not line:
                        raise EOFError('adapter closed stdout')
                    n = int(line.decode().split(':', 1)[1])
                    assert self.p.stdout.readline() == b'\r\n'
                    self.messages.put(json.loads(self.p.stdout.read(n)))
            except Exception as e:
                self.messages.put(e)
        threading.Thread(target=reader, daemon=True).start()
    def wait(self, predicate):
        for i, message in enumerate(self.pending):
            if predicate(message):
                return self.pending.pop(i)
        while True:
            m = self.messages.get(timeout=15)
            if isinstance(m, Exception):
                raise m
            if predicate(m):
                return m
            self.pending.append(m)
    def request(self, command, args=None, success=True):
        self.seq += 1
        b = json.dumps(dict(seq=self.seq, type='request', command=command, arguments=args or {})).encode()
        self.p.stdin.write(f'Content-Length: {len(b)}\r\n\r\n'.encode() + b)
        self.p.stdin.flush()
        reply = self.wait(lambda m: m.get('request_seq') == self.seq)
        assert reply['success'] == success, reply
        return reply.get('body', {})
    def event(self, event):
        return self.wait(lambda m: m.get('event') == event)['body']
    def close(self):
        try:
            if self.p.poll() is None:
                self.request('disconnect')
                self.p.wait(timeout=5)
            assert self.p.returncode == 0, self.p.stderr.read().decode()
        finally:
            if self.p.poll() is None:
                self.p.kill()
                self.p.wait()


def registers(c, scope):
    """The registers by peripheral: open Port C, set a latch bit, read it back in Watch."""
    assert scope['name'] == 'Registers' and scope['expensive'], scope
    def lines(reference):
        return {v['name']: v for v in c.request('variables', {'variablesReference':reference})['variables']}
    groups = lines(scope['variablesReference'])
    assert {'CPU', 'Interrupts', 'Timer 1', 'UART 1', 'ADC'} <= groups.keys(), groups.keys()
    port = groups['Port C']['variablesReference']
    latch = lines(port)['LATC']
    assert latch['evaluateName'] == 'LATC' and 'LATC3' in lines(latch['variablesReference']), latch
    c.request('setVariable', {'variablesReference':latch['variablesReference'], 'name':'LATC3', 'value':'1'})
    assert lines(port)['LATC']['value'].split()[1:] == ['LATC3'], lines(port)['LATC']
    c.request('setVariable', {'variablesReference':port, 'name':'LATC', 'value':'0'})
    assert c.request('evaluate', {'expression':'LATC'})['result'].split()[0] == '0'


def conditions(binary, basil, part, d, head):
    """Conditional and hit-count breakpoints, log messages, and an array that opens in the editor."""
    src = d / 'cond.bas'
    text = head + '''Dim n As Byte
Dim total As Word
Dim last(4) As Byte
For n = 1 To 20
    total = total + n
    last(n And 3) = n
Next
'''
    src.write_text(text)
    line = text.splitlines().index('    total = total + n') + 1
    subprocess.run([str(basil), '-g', '-O0', '--keep-vars', str(src), '-o', str(d/'cond.hex')], check=True, capture_output=True)
    c = Client(binary)
    try:
        caps = c.request('initialize', {'adapterID':'picsim'})
        for name in ['supportsConditionalBreakpoints', 'supportsHitConditionalBreakpoints', 'supportsLogPoints']:
            assert caps[name], name
        c.request('launch', {'program':str(d/'cond.hex'), 'device':part})
        c.event('initialized')
        def set_bps(*bps):
            return c.request('setBreakpoints', {'source':{'path':str(src)}, 'breakpoints':[dict(line=line, **b) for b in bps]})['breakpoints']
        def go():
            c.request('continue', {'threadId':1})
            return c.event('stopped')
        def value(expression):
            return c.request('evaluate', {'expression':expression, 'frameId':1})
        bad = set_bps({'condition':'nosuch = 1'}, {'hitCondition':'soon'})
        assert not any(b['verified'] for b in bad) and 'nosuch' in bad[0]['message'], bad
        ok = set_bps({'condition':'n = 7 And total > 20'}, {'condition':'n Mod 5 = 0', 'logMessage':'n={n} total={total}'})
        assert all(b['verified'] for b in ok), ok
        c.request('configurationDone')
        c.event('stopped')
        assert go()['reason'] == 'breakpoint'
        assert value('n')['result'].split()[0] == '7'
        printed = c.event('output')
        assert printed['output'] == 'n=5 total=10\n' and printed['line'] == line, printed
        set_bps({'hitCondition':'3'})
        go()
        assert value('n')['result'].split()[0] == '10', 'the third time from here'
        array = value('last')
        assert array['indexedVariables'] == 4, array
        got = c.request('variables', {'variablesReference':array['variablesReference'], 'filter':'indexed', 'start':0, 'count':4})['variables']
        assert [v['value'].split()[0] for v in got] == ['8', '9', '6', '7'], got
        c.request('setVariable', {'variablesReference':array['variablesReference'], 'name':got[2]['name'], 'value':'200'})
        assert value(got[2]['evaluateName'])['result'].split()[0] == '200'
    finally:
        c.close()


def run(binary, basil, part):
    with tempfile.TemporaryDirectory(prefix='picsim-dap-') as directory:
        d = Path(directory)
        cfg = 'FEXTOSC = OFF, RSTOSC = HFINTOSC_32MHZ, WDTE = OFF, LVP = ON' if part.startswith('16') else 'FEXTOSC = OFF, RSTOSC = HFINTOSC_64MHZ, WDTE = OFF, LVP = ON'
        text = f'''Program Dap
Device = {part}
Clock = {32 if part.startswith('16') else 64}
Config {cfg}
Dim value As Byte
Sub AddOne()
    value = value + 1
End Sub
value = 1
AddOne()
value = value + 1
'''
        src = d / 'dap.bas'
        src.write_text(text)
        subprocess.run([str(basil), '-g', '-O0', '--keep-vars', str(src), '-o', str(d/'dap.hex')], check=True, capture_output=True)
        c = Client(binary)
        try:
            c.request('threads', success=False)
            caps = c.request('initialize', {'adapterID':'picsim', 'linesStartAt1':True})
            assert caps['supportsConfigurationDoneRequest']
            c.request('launch', {'program':str(d/'dap.hex'), 'device':part})
            c.event('initialized')
            c.request('launch', {'program':str(d/'dap.hex'), 'device':part}, success=False)
            bps = c.request('setBreakpoints', {'source':{'path':str(src)}, 'breakpoints':[{'line':10},{'line':999}]})
            assert bps['breakpoints'][0]['verified'] and not bps['breakpoints'][1]['verified'], bps
            assert c.request('loadedSources')['sources']
            c.request('configurationDone')
            assert c.event('stopped')['reason'] == 'entry'
            c.request('continue', {'threadId':1})
            assert c.event('stopped')['reason'] == 'breakpoint'
            frames = c.request('stackTrace', {'threadId':1})['stackFrames']
            assert frames[0]['line'] == 10, frames
            call_address = frames[0]['instructionPointerReference']
            scopes = c.request('scopes', {'frameId':frames[0]['id']})['scopes']
            variables = c.request('variables', {'variablesReference':scopes[1]['variablesReference']})['variables']
            assert any(v['value'].split()[0]=='1' for v in variables), variables
            assert c.request('evaluate', {'expression':'value'})['result'].split()[0] == '1'
            registers(c, scopes[2])
            assert c.request('evaluate', {'expression':'value + 1'})['result'].split()[0] == '2'
            c.request('evaluate', {'expression':'nosuch + 1'}, success=False)
            c.request('stepIn', {'threadId':1})
            c.event('stopped')
            frames = c.request('stackTrace', {'threadId':1})['stackFrames']
            assert len(frames) >= 2, frames
            c.request('stepOut', {'threadId':1})
            c.event('stopped')
            assert c.request('evaluate', {'expression':'value'})['result'].split()[0]=='2'
            c.request('setBreakpoints', {'source':{'path':str(src)}, 'breakpoints':[]})
            c.request('continue', {'threadId':1})
            try:
                stopped = c.event('stopped')
            except queue.Empty:
                c.request('pause', {'threadId':1})
                raise AssertionError(c.request('stackTrace', {'threadId':1}))
            assert 'Halt' in stopped['description'], stopped
            assert c.request('evaluate', {'expression':'value'})['result'].split()[0]=='3'
            c.request('restart')
            assert c.event('stopped')['reason']=='entry'
            assert c.request('evaluate', {'expression':'cycles'})['result']=='0'
            bps = c.request('setInstructionBreakpoints', {'breakpoints':[{'instructionReference':call_address}]})
            assert bps['breakpoints'][0]['verified'], bps
            c.request('continue', {'threadId':1})
            assert c.event('stopped')['reason']=='breakpoint'
            c.request('next', {'threadId':1})
            assert c.event('stopped')['reason']=='step'
            assert c.request('evaluate', {'expression':'value'})['result'].split()[0]=='2'
            assert c.request('stackTrace', {'threadId':1})['totalFrames']==1
            c.request('next', {'threadId':1, 'granularity':'instruction'})
            c.event('stopped')
            c.request('setInstructionBreakpoints', {'breakpoints':[]})

        finally:
            c.close()
        conditions(binary, basil, part, d, text[:text.index('Dim value')])
        # A program that never halts must still respond to pause and disconnect.
        text = text[:text.index('Dim value')] + 'While True\nWend\n'
        src.write_text(text)
        subprocess.run([str(basil), str(src), '-o', str(d/'loop.hex')], check=True, capture_output=True)
        c = Client(binary)
        try:
            c.request('initialize', {'adapterID':'picsim'})
            c.request('launch', {'program':str(d/'loop.hex'), 'device':part, 'stopOnEntry':False})
            c.event('initialized')
            c.request('configurationDone')
            c.request('pause', {'threadId':1})
            assert c.event('stopped')['reason']=='pause'
        finally:
            c.close()
        print(f'PASS DAP {part}: source breakpoints, frames, variables, stepping, halt, restart, pause, conditions, log messages, arrays, registers')

if __name__ == '__main__':
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('--adapter', type=Path, default=ROOT/'target/debug/basil-sim-dap')
    ap.add_argument('--basil', type=Path, default=ROOT.parent/'Basic_Compiler/target/release/basil')
    a = ap.parse_args()
    for part in ['18F27Q10','16F17146']:
        run(a.adapter, a.basil, part)
