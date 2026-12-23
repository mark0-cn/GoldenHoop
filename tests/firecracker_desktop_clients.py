"""Local stdio helpers for real browser and Rust SDK KVM acceptance."""
import base64
from contextlib import contextmanager
import hashlib
import json
import os
from pathlib import Path
import queue
import subprocess
import sys
import threading


class Pipe:
    def __init__(self, args, **kwargs):
        self.p = subprocess.Popen(args, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                  stderr=subprocess.DEVNULL, text=True, encoding='utf-8', **kwargs)
        self.lines = queue.Queue()
        def read():
            try:
                for line in self.p.stdout:
                    self.lines.put(line.rstrip())
            finally:
                self.lines.put(None)
        self.reader = threading.Thread(target=read, daemon=True)
        self.reader.start()

    def send(self, value):
        self.p.stdin.write(value + '\n')
        self.p.stdin.flush()

    def read(self, *, timeout=45):
        try:
            line = self.lines.get(timeout=timeout)
        except queue.Empty:
            raise TimeoutError(f"private driver returned no response within {timeout}s") from None
        if line is None:
            raise RuntimeError('private driver closed')
        return line

    def close(self):
        if self.p.stdin and not self.p.stdin.closed:
            self.p.stdin.close()
        try:
            self.p.wait(timeout=12)
        except subprocess.TimeoutExpired:
            self.p.kill()
            self.p.wait()
        self.reader.join(timeout=2)
        self.p.stdout.close()


def system_env():
    # Windows uppercases names in os.environ. Winsock needs SYSTEMROOT; Edge
    # discovery also uses ProgramFiles. Never inherit CI credentials or API tokens.
    keep = {'PATH','SYSTEMROOT','WINDIR','SYSTEMDRIVE','COMSPEC','PROGRAMFILES','PROGRAMFILES(X86)',
            'PROGRAMW6432','TEMP','TMP','LANG','LD_LIBRARY_PATH'}
    return {k:v for k,v in os.environ.items() if k.upper() in keep}


@contextmanager
def browser():
    source = Path(__file__).with_name('firecracker_desktop_browser.py').resolve()
    env = {**system_env(), **{k: v for k, v in os.environ.items() if k in {
        'PLAYWRIGHT_BROWSERS_PATH','GH_DESKTOP_BROWSER_CHANNEL','WSL_INTEROP','WSL_DISTRO_NAME'}}}
    args = [sys.executable, '-B', str(source)]
    options = {}
    win_python = os.environ.get('GH_DESKTOP_WINDOWS_PYTHON')
    if win_python:
        # Optional on a *single* explicitly configured WSL/KVM host. Windows must
        # already reach the same 127.0.0.1 address. No tunnel or port is created.
        if not os.environ.get('WSL_DISTRO_NAME') or not Path(win_python).is_absolute():
            raise ValueError('native Windows browser requires local WSL interop and an absolute interpreter path')
        args = [win_python, '-B', subprocess.check_output(['wslpath','-w',str(source)], text=True).strip()]
        env['GH_DESKTOP_BROWSER_CHANNEL'] = 'msedge'
        env['WSLENV'] = 'GH_DESKTOP_BROWSER_CHANNEL'
    elif os.name != 'nt' and os.geteuid() == 0:
        import pwd
        uid = int(os.environ.get('SUDO_UID') or os.environ['GH_DESKTOP_BROWSER_UID'])
        account = pwd.getpwuid(uid)
        assert uid > 0
        options.update(user=uid, group=account.pw_gid, extra_groups=[])
        env.update(HOME=account.pw_dir, USER=account.pw_name, LOGNAME=account.pw_name)
    else:
        env.update({k:v for k,v in os.environ.items() if k in ('HOME','USERPROFILE','APPDATA','LOCALAPPDATA')})
    pipe = Pipe(args, env=env, **options)
    try:
        # Cold Playwright startup includes browser launch, a fresh context and
        # CDP setup. Keep the shorter limit for every subsequent viewer RPC.
        info = json.loads(pipe.read(timeout=120))
        assert 'version' in info and (not win_python or info['os'] == 'Windows'), info
        def call(op, **payload):
            pipe.send(json.dumps(dict(op=op, **payload)))
            reply = json.loads(pipe.read())
            assert 'error' not in reply, reply
            return reply
        yield info, call
    finally:
        if pipe.p.poll() is None:
            try:
                pipe.send('{"op":"quit"}')
            except BrokenPipeError:
                pass
        pipe.close()


def screenshot(call, label, output, *, different_from=None):
    value = call('screen', keep_private=bool(output), different_from=different_from)
    if output:
        # Only an explicitly selected local directory can retain image content.
        # CI records only the checksum, dimensions and byte count in its report.
        data = base64.b64decode(value.pop('png'), validate=True)
        assert hashlib.sha256(data).hexdigest() == value['png_sha256']
        output.mkdir(mode=0o700, exist_ok=True)
        assert output.is_dir() and not output.is_symlink()
        with (output / (label+'.png')).open('xb') as fp:
            fp.write(data)
    return value


@contextmanager
def rust(action, endpoint, token, binding, **args):
    exe = Path(os.environ['GH_DESKTOP_RUST_DRIVER']).resolve(strict=True)
    # Credentials and one-time links travel only in private pipes; nothing is logged.
    pipe = Pipe([str(exe), '--exact', 'private_call', '--ignored', '--nocapture'],
                env={**system_env(), 'GH_DESKTOP_PRIVATE_PIPE':'1'})
    try:
        pipe.send(json.dumps(dict(action=action, endpoint=endpoint, token=token, workspace=binding['workspace_id'],
                                  generation=binding['generation'], sandbox=binding['sandbox_id'], **args)))
        while not pipe.read().endswith('GH_READY'):
            pass
        def run():
            pipe.send('go')
            while True:
                line = pipe.read()
                if 'GH_RESULT ' in line:
                    return json.loads(line.split('GH_RESULT ',1)[1])
        yield run
    finally:
        pipe.close()
