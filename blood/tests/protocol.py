#!/usr/bin/env python3
"""Exercise CLI, worktree selectors, saved history and MCP without starting an owner.

Optional --reference compares the same isolated read-only requests with a supplied
Flimru executable. This test never asks that executable to run an application.
"""
import argparse
from hashlib import sha256
import json
import os
from pathlib import Path
import subprocess
import tempfile


def fixture(root):
    project = root / 'mobile'
    project.mkdir()
    (project / '.vscode').mkdir()
    (project / 'lib').mkdir()
    (project / 'lib/main.dart').touch()
    (project / '.vscode/launch.json').write_text(json.dumps({'configurations': [
        {'name': f'Sample {n}', 'type': 'dart', 'request': 'launch',
         'program': 'lib/main.dart', 'env': {'APP_KEY': 'private-example'},
         'toolArgs': ['--dart-define=API=private-define']} for n in range(52)
    ]}))
    sdk = root / 'sdk'
    sdk.write_text("""#!/bin/sh
[ "$1" = devices ] || exit 78
echo '[{"name":"Sample phone","id":"alpha","isSupported":true,"targetPlatform":"android-arm64"}]'
""")
    sdk.chmod(0o700)
    env = dict(os.environ, HOME=str(root), XDG_CONFIG_HOME=str(root), TMPDIR=str(root),
               GIT_CONFIG_NOSYSTEM='1', GIT_CONFIG_GLOBAL=os.devnull)
    for k in ('GIT_DIR', 'GIT_COMMON_DIR', 'GIT_WORK_TREE', 'GIT_INDEX_FILE'):
        env.pop(k, None)
    git = ['git', '-c', 'core.hooksPath=/dev/null', '-c', 'user.name=Fixture',
           '-c', 'user.email=test@example.invalid', '-c', 'commit.gpgsign=false']
    for args in (['init', '-qb', 'main'], ['add', '.'], ['commit', '-qm', 'Fixture'],
                 ['worktree', 'add', '-qb', 'side', str(root / 'other checkout')]):
        subprocess.run(git+args, cwd=project, check=True, env=env, timeout=10)
    history = root / 'flimru-run-history'
    history.mkdir(0o700)
    history = history / sha256(os.fsencode(project)).hexdigest()
    history.mkdir(0o700)
    saved_id = '00001741147810000000-9001-1'
    saved = history / (saved_id + '.json')
    saved.write_text(json.dumps(dict(id=saved_id, started_millis=1741147810000,
                                     configuration='Sample 0', device='Sample phone',
                                     outcome='Exited with code 0', error_summary=None,
                                     text='one line\nsecond ✅\n', truncated=False)))
    saved.chmod(0o600)
    return project, sdk, env, saved


def exercise(binary, project, sdk, env, saved):
    reports = {}
    common = ['--flutter', str(sdk), '--state', str(project.parent/'state.json')]

    def run(*args, payload=b'', code=0):
        # Clap uses argv[0] in help. Keep the public command name even when
        # the reference executable is a preserved copy named flimru-rust.
        proc = subprocess.run(['flimru', *args], executable=binary, input=payload, cwd=project, env=env,
                              capture_output=True, timeout=20)
        assert proc.returncode == code, (args, proc.returncode, proc.stderr[:350])
        assert b'private-example' not in proc.stdout and b'private-define' not in proc.stdout
        return proc.stdout.decode()

    def cli(*args):
        return json.loads(run('session', *common, *args))

    for args in [[], ['session'], ['mcp'], *[['session', sub] for sub in
                 ('targets','start','list','inspect','reload','restart','stop','control','logs','history')]]:
        reports['help ' + ' '.join(args)] = run(*args, '--help')
    reports['version'] = run('--version')
    for args in (['help','help'], ['help','session','start'], ['session','help','help'],
                 ['session','help','history'], ['session','--help','unused']):
        reports['nested ' + ' '.join(args)] = run(*args)
    for args in (['session','--version'], ['session','start','-V'], ['mcp','--version'],
                 ['mcp','help'], ['session','help','missing'], ['help','missing'],
                 ['--state','fixture','session','list'], ['session','targets','--config_offset','0'],
                 ['session','list','--follow'], ['session','logs','x','--follow','--follow'],
                 ['session','list','--project','.','--project','.'], ['session','--state=','list'],
                 ['session','history','--config-offset','0'], ['session','--state','-h','list']):
        run(*args, code=2)
    reports['check'] = run(*common, '--check')
    targets = reports['first'] = cli('targets')
    assert len(targets['configurations']) == 50 and targets['next_config_offset'] == 50
    assert len(targets['worktrees']) == 2
    token = next(t['selector'] for t in targets['worktrees'] if t['name'] == 'side')
    assert token.startswith('wt:')
    side = reports['side'] = cli('targets', '--worktree', token, '--config-offset', '50')
    assert len(side['configurations']) == 2 and side['next_config_offset'] is None
    assert side['workspace'] == str(project.parent / 'other checkout')
    reports['list'] = cli('list')
    reports['global project'] = cli('--project','missing','list','--project','.')
    assert reports['list']['sessions'] == []
    for args in (['inspect','none'], ['logs','none'], ['control','none','reload']):
        result = subprocess.run(['flimru','session',*common,*args], executable=binary, cwd=project, env=env,
                                capture_output=True, timeout=7)
        assert result.returncode == 1 and not result.stdout
        reports['missing '+args[0]] = result.stderr.decode()
    reports['history'] = cli('history')
    assert reports['history']['runs'][0]['id'] == saved.stem
    reports['history text'] = run('session', *common, 'history', saved.stem)
    saved.chmod(0o644)
    try:
        run('session', *common, 'history', saved.stem, code=1)
    finally:
        saved.chmod(0o600)

    def mcp(version):
        messages = []

        def send(method, params=None, notify=False):
            msg = dict(jsonrpc='2.0', method=method, params=params or {})
            if not notify:
                msg['id'] = len(messages)
            messages.append(msg)

        send('ping')
        send('tools/list')
        send('initialize', {'protocolVersion':version})
        send('notifications/initialized', notify=True)
        send('tools/list')
        for action,args in [('sessions', {}), ('history', {'id':saved.stem, 'cursor':0, 'limit':12}),
                            ('targets', {'worktree':token, 'config_offset':50}),
                            ('logs', {'id':'none','limit':3}), ('start', {'device':'alpha','worktree':None}),
                            ('control', {'id':'none','control':'stop','action':'invalid'})]:
            send('tools/call', {'name':'flimru_'+action, 'arguments':args})
        send('unknown')
        payload = b'broken\n' + b''.join(json.dumps(msg).encode()+b'\n' for msg in messages)
        rows = [json.loads(line) for line in run('mcp', *common, payload=payload).splitlines()]
        assert rows[0]['error']['code'] == -32700 and rows[2]['error']['code'] == -32002
        assert len(rows[4]['result']['tools']) == 6 and rows[-1]['error']['code'] == -32601
        for row in rows[5:8]:
            result = row['result']
            assert 'isError' not in result, result
            data = json.loads(result['content'][0]['text'])
            result['content'][0]['text'] = data
            if version in ('2025-03-26','2024-11-05'):
                assert 'structuredContent' not in result
            else:
                assert result['structuredContent'] == data
        assert all(r['result']['isError'] for r in rows[8:11])
        return rows

    for version in ('2025-11-25','2025-06-18','2025-03-26','2024-11-05','future'):
        reports[version] = mcp(version)
    run('mcp', *common, payload=b'a'*32768 + b'\n', code=1)
    assert not (project.parent / 'state.json').exists()
    return reports


def compare(actual, expected, path=''):
    assert type(actual) == type(expected), (path, type(actual), type(expected))
    if isinstance(actual, dict):
        assert actual.keys() == expected.keys(), (path, actual.keys() ^ expected.keys())
        for key in actual:
            compare(actual[key], expected[key], path+'/'+key)
    elif isinstance(actual, list):
        assert len(actual) == len(expected), (path, len(actual),len(expected))
        for index,(a,b) in enumerate(zip(actual,expected)):
            compare(a,b,path+'/'+str(index))
    else:
        assert actual == expected, (path, str(actual)[:140], str(expected)[:140])


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('binary', type=Path)
    parser.add_argument('--reference', type=Path)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix='flimru-protocol-') as tmp:
        params = fixture(Path(tmp).resolve())
        actual = exercise(args.binary.resolve(strict=True), *params)
        if args.reference:
            compare(actual, exercise(args.reference.resolve(strict=True), *params))
        print(f'{len(actual)} reports verified including worktree identity, history and five MCP negotiations')
