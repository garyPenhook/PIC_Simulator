#!/usr/bin/env python3
"""Package rebuilt Linux release binaries, documentation and the VS Code extension."""
import hashlib
import json
from pathlib import Path
import platform
import shutil
import subprocess
import sys
import tarfile
import tempfile
import tomllib
import zipfile

ROOT = Path(__file__).resolve().parents[1]
# (platform.system(), platform.machine()) to the platform's name in the archive.
TARGETS = {
    ('Linux', 'x86_64'): 'linux-x86_64',
    ('Windows', 'AMD64'): 'windows-x86_64',
    ('Darwin', 'x86_64'): 'macos-x86_64',
    ('Darwin', 'arm64'): 'macos-arm64',
}


def main():
    target = TARGETS.get((platform.system(), platform.machine()))
    if target is None:
        raise SystemExit(f'No release package for {platform.system()} {platform.machine()}')
    windows = target.startswith('windows')
    exe = '.exe' if windows else ''
    version = tomllib.loads((ROOT / 'Cargo.toml').read_text(encoding='utf-8'))['workspace']['package']['version']
    name = f'picsim-{version}-{target}'
    output = ROOT / 'target' / 'dist' / version
    output.mkdir(parents=True, exist_ok=True)
    subprocess.run([sys.executable, str(ROOT / 'scripts/package-vscode.py')], check=True)
    extension = json.loads((ROOT / 'tools/vscode-picsim/package.json').read_text(encoding='utf-8'))
    vsix = f"{extension['name']}-{extension['version']}.vsix"
    with tempfile.TemporaryDirectory(prefix='picsim-package-') as temporary:
        bundle = Path(temporary) / name
        bundle.mkdir()
        for binary in ('pic-sim', 'basil-sim', 'basil-sim-dap'):
            shutil.copy2(ROOT / 'target/release' / (binary + exe), bundle / (binary + exe))
        shutil.copytree(ROOT / 'devices', bundle / 'devices')
        (bundle / 'docs').mkdir()
        for document in ('PicSim_Manual.pdf', 'MANUAL.md', 'DAP.md', 'FACTS-SIM.md',
                         'REGRESSION-2026-11-17.md', f'RELEASE-{version}.md'):
            shutil.copy2(ROOT / 'docs' / document, bundle / 'docs' / document)
        shutil.copytree(ROOT / 'docs/images', bundle / 'docs/images')
        examples = bundle / 'examples'
        examples.mkdir()
        for example in ('blink_q10.bas', 'blink.stim.toml'):
            shutil.copy2(ROOT / 'tests/sim' / example, examples / example)
        run = '.\\' if windows else './'
        (bundle / 'README.txt').write_text(
            f'PicSim {version}\n\n'
            f'Run {run}pic-sim{exe} for the GUI or {run}basil-sim{exe} --help for the CLI.\n'
            'Keep devices/ beside the binaries. See docs/ for setup and limits.\n'
            'The examples require the separately installed Basil compiler.\n'
            f'These are {target} binaries; they need compatible system libraries, and\n'
            'the GUI also needs a graphical desktop. See the release notes\n'
            '(PicSim is developed and tested on Linux).\n',
            encoding='utf-8')
        if windows:
            archive = output / f'{name}.zip'
            with zipfile.ZipFile(archive, 'w', zipfile.ZIP_DEFLATED) as bundled:
                for path in sorted(bundle.rglob('*')):
                    bundled.write(path, path.relative_to(temporary))
        else:
            archive = output / f'{name}.tar.gz'
            with tarfile.open(archive, 'w:gz') as tar:
                tar.add(bundle, arcname=name)
    shutil.copy2(ROOT / 'docs/PicSim_Manual.pdf', output / 'PicSim_Manual.pdf')
    shutil.copy2(ROOT / 'target' / vsix, output / vsix)
    # The VSIX is the same extension on every platform but not the same bytes: only the Linux build's is listed.
    linux = target == 'linux-x86_64'
    assets = [archive, output / 'PicSim_Manual.pdf'] + ([output / vsix] if linux else [])
    checksums = []
    for asset in assets:
        with asset.open('rb') as stream:
            checksums.append(f'{hashlib.file_digest(stream, "sha256").hexdigest()}  {asset.name}\n')
    # Linux keeps the plain name; the others are told apart, so that one release can hold them all.
    sums = 'SHA256SUMS' if linux else f'SHA256SUMS-{target}'
    (output / sums).write_text(''.join(checksums), encoding='utf-8', newline='\n')
    print(output)


if __name__ == '__main__':
    main()
