#!/usr/bin/env python3
"""Generate dependency/asset notices offline from Cargo metadata and installed npm packages.

Usage: python scripts/public-notices.py --tree EXPORT --node-modules DIRECTORY
No registry access, dependency updates or source/license downloads are performed.
All cached license texts are embedded, with their package-local filenames.
"""
import argparse
import json
from pathlib import Path
import re
import subprocess

BAD = re.compile(r'GPL-2\.0-only|EPL-1\.0|CDDL|SSPL|BUSL|Commons.?Clause|proprietary', re.I)


def license_files(directory):
    result = []
    for path in sorted(directory.glob('*')):
        if path.is_file() and re.match(r'(?:licen[sc]e|copying|notice|copyright)(?:[._-]|$)', path.name, re.I):
            text = path.read_text(encoding='utf-8', errors='replace').strip()
            if text:
                result.append((path.name, text))
    return result


def generate(tree, node_modules, output, report):
    tree = Path(tree).resolve()
    modules = Path(node_modules).resolve()
    metadata = json.loads(subprocess.check_output(['cargo', 'metadata', '--offline', '--locked', '--format-version', '1'], cwd=tree))
    workspace = set(metadata['workspace_members'])
    rust = []
    for package in metadata['packages']:
        if package['id'] in workspace:
            continue
        directory = Path(package['manifest_path']).parent
        rust.append({'name': package['name'], 'version': package['version'], 'license': package['license'] or 'UNKNOWN', 'texts': license_files(directory)})
    # The independently locked fuzz workspace adds libfuzzer-sys and its build deps.
    fuzz = json.loads(subprocess.check_output(['cargo', 'metadata', '--manifest-path', 'fuzz/Cargo.toml', '--offline', '--locked', '--format-version', '1'], cwd=tree))
    known = {(p['name'], p['version']) for p in rust}
    for package in fuzz['packages']:
        if package['source'] is not None and (package['name'], package['version']) not in known:
            directory = Path(package['manifest_path']).parent
            rust.append({'name': package['name'], 'version': package['version'], 'license': package['license'] or 'UNKNOWN', 'texts': license_files(directory)})
            known.add((package['name'], package['version']))
    lock = json.loads((tree / 'apps/desktop/package-lock.json').read_text())
    node = []
    for key, entry in lock['packages'].items():
        if not key:
            continue
        local = modules.parent / key
        if (local / 'package.json').exists():
            package = json.loads((local / 'package.json').read_text(encoding='utf-8'))
            name = package['name']
            license = package.get('license', entry.get('license', 'UNKNOWN'))
            if isinstance(license, dict):
                license = license.get('type', 'UNKNOWN')
            texts = license_files(local)
            version = package['version']
            if version != entry['version']:
                raise RuntimeError(f'installed npm version differs from lock: {name}')
        elif entry.get('optional'):
            name = key.split('node_modules/')[-1]
            version = entry['version']
            license = entry.get('license', 'UNKNOWN')
            texts = []
        else:
            raise RuntimeError(f'required npm package not installed: {key}')
        node.append({'name': name, 'version': version, 'license': license, 'texts': texts})
    rust.sort(key=lambda p: (p['name'], p['version']))
    node.sort(key=lambda p: (p['name'], p['version']))
    findings = []
    for ecosystem, packages in [('Rust', rust), ('npm', node)]:
        for package in packages:
            if BAD.search(package['license']):
                compatible = 'Apache-2.0' if package['license'] == 'Apache-2.0 OR GPL-2.0-only' else None
                findings.append({'ecosystem': ecosystem, **{k: package[k] for k in ('name', 'version', 'license')}, 'finding': 'GPL-2.0-only alternative is incompatible; use Apache-2.0' if compatible else 'incompatible license term; distribution blocked pending review', 'selected_license': compatible})
            if package['license'] in {'UNKNOWN', 'UNLICENSED'}:
                findings.append({'ecosystem': ecosystem, **{k: package[k] for k in ('name', 'version', 'license')}, 'finding': 'missing/proprietary license; distribution blocked pending review'})
    lines = ['# Third-party notices', '',
             'Generated offline from `cargo metadata --offline --locked` for the main and fuzz',
             'workspaces, the exported npm lockfile and locally installed `node_modules`.',
             'Dependencies and bundled data retain their original licenses; they are not',
             'relicensed by the project\'s AGPL-3.0-only declaration.', '',
             '## Bundled assets', '',
             '- **game-icons.net:** CC BY 3.0. Icons made by Lorc, Delapouite, Skoll,',
             '  Caro Asercion, Kier Heyl, Aussiesim, Carl Olsen, Cathelineau, DarkZaitzev,',
             '  Lord Berandas, Sbed, SeregaCthtuf, Willdabeast and Zajkonur. Original shapes',
             '  are retained; backgrounds were removed and fills changed to currentColor.',
             '  See `apps/desktop/src/shared/ui/icons/game/ATTRIBUTION.md` and `LICENSE.txt`.',
             '  Source: https://game-icons.net; license: https://creativecommons.org/licenses/by/3.0/.',
             '- **Fonts:** Inter (Rasmus Andersson), Fira Code (Nikita Prokopov), Monda',
             '  and Saira (their respective authors): SIL OFL 1.1. Keep the complete',
             '  copyright and OFL notices in `apps/desktop/src/shared/fonts/*-OFL.txt`.',
             '- **RNNoise / nnnoiseless:** BSD-3-Clause. RNNoise copyright Jean-Marc Valin',
             '  and contributors; nnnoiseless copyright its contributors. Cached license',
             '  texts are reproduced with the Rust package notices below. Sonora and',
             '  Opus-related packages retain their individual notices as well.',
             '- **Emoji:** Twemoji artwork, copyright Twitter and contributors, maintained',
             '  by jdecked/twemoji, CC BY 4.0; distributed by @iconify-json/twemoji.',
             '  Emojibase data is MIT; Unicode CLDR data is Unicode-3.0. See',
             '  `apps/desktop/src/shared/emoji/EMOJI-NOTICES.txt` for the bundled notices.',
             '- **Sounds:** no external sound recordings are bundled. Notification tones',
             '  are synthesized locally from original score data. The executable code is',
             '  AGPL-3.0-only; compositions/artwork follow `ARTWORK-NOTICE.md`.',
             '- **Word lists:** LDNOOBW English/Turkish, copyright Shutterstock, CC BY 4.0;',
             '  ooguz Turkish blacklist, CC BY-SA 4.0. Original notices and license texts',
             '  remain in `crates/hub-app/data/profanity/`. These are separately licensed',
             '  data files, not AGPL code.', '', '## License review', '',
             f'Inventory: {len(rust)} Rust package versions and {len(node)} npm package entries.',
             'Platform-specific optional npm packages may be absent locally; their license',
             'declarations come from the lockfile. This includes build tools and test dependencies',
             'needed by retained protocol tests, not only packages linked into the app.', '']
    if findings:
        for f in findings:
            lines.append(f"- REVIEW: {f['ecosystem']} {f['name']} {f['version']}: {f['license']} — {f['finding']}")
    else:
        lines.append('No GPL-2.0-only, EPL-1.0, CDDL, SSPL, BUSL, Commons Clause, proprietary or missing license declarations were found in this inventory.')
    lines += ['', 'SPDX alternatives such as MIT OR Apache-2.0 permit the compatible alternative.',
              'MPL-2.0 packages retain their file-level notices. Asset CC licenses and OFL',
              'remain attached to the assets. The owner must obtain legal review of the',
              'combined distribution, the reserved artwork, and the CLA before publication.', '']
    for title, packages in [('Rust dependencies', rust), ('npm dependencies', node)]:
        lines += ['## ' + title, '', '| Package | Version | Declared license |', '| --- | --- | --- |']
        for p in packages:
            lines.append(f"| {p['name']} | {p['version']} | {str(p['license']).replace('|', '/')} |")
        lines.append('')
    # License/copyright texts are mandatory redistribution notices, not project docs.
    lines += ['## Cached dependency license texts', '']
    for title, packages in [('Rust', rust), ('npm', node)]:
        for p in packages:
            if not p['texts']:
                continue
            lines += [f"### {title}: {p['name']} {p['version']}", '']
            for name, text in p['texts']:
                lines += [f'**{name}**', '', '````text', text.replace('````', '~~~~'), '````', '']
    output, report = Path(output), Path(report)
    output.parent.mkdir(parents=True, exist_ok=True)
    report.parent.mkdir(parents=True, exist_ok=True)
    output.write_text('\n'.join(lines) + '\n', encoding='utf-8', newline='\n')
    inventory = {'rust_count': len(rust), 'npm_count': len(node), 'findings': findings}
    report.write_text(json.dumps(inventory, indent=2) + '\n', encoding='utf-8')
    print(f'{len(rust)} Rust, {len(node)} npm; {len(findings)} license findings; {output}')
    return inventory


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--tree', required=True)
    parser.add_argument('--node-modules', required=True)
    audit = Path(__file__).resolve().parent.parent / 'target/public-export-audit'
    parser.add_argument('--output', default=str(audit / 'THIRD-PARTY-NOTICES.md'))
    parser.add_argument('--report', default=str(audit / 'license-findings.json'))
    args = parser.parse_args()
    inventory = generate(args.tree, args.node_modules, args.output, args.report)
    if any(not f.get('selected_license') for f in inventory['findings']):
        raise SystemExit('incompatible or unknown dependency license: see ' + args.report)


if __name__ == '__main__':
    main()
