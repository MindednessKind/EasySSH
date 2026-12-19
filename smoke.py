import asyncio, json, logging, os, re, subprocess, sys, tempfile, threading
from pathlib import Path
import asyncssh, winpty
from pyftpdlib.authorizers import DummyAuthorizer
from pyftpdlib.handlers import FTPHandler
from pyftpdlib.servers import FTPServer

logging.disable(logging.CRITICAL)
local_build='--local' in sys.argv
if local_build:
    sys.argv.remove('--local')
commands = []
attempts = []

class LocalSSH(asyncssh.SSHServer):
    def begin_auth(self, username):
        self.user = username
        return username in ('direct', 'interactive', 'enroll')

    def password_auth_supported(self):
        return self.user in ('direct','enroll')

    def public_key_auth_supported(self):
        return self.user == 'enroll'

    def validate_public_key(self, username, key):
        return self.authorized.is_file() and key.export_public_key().strip() in self.authorized.read_bytes().splitlines()

    def validate_password(self, username, password):
        attempts.append(username)
        return password == 'fixture-only'

    def kbdint_auth_supported(self):
        return self.user == 'interactive'

    def get_kbdint_challenge(self, username, lang, submethods):
        return ('', '', '', [('Password: ', False)])

    def validate_kbdint_response(self, username, responses):
        attempts.append(username)
        return responses == ['fixture-only']

async def shell(process):
    if process.command:
        command = process.command
        commands.append(command)
        if command == 'cli-fixture':
            process.stdout.write(process.get_extra_info('username') + (' fixture-only' if process.get_extra_info('username') == 'direct' else ' key'))
        elif 'ps -eo' in command:
            process.stdout.write('PID USER CPU MEM COMMAND\n456 demo 10 25 sample-worker\n')
        elif '/proc/456/stat' in command:
            process.stdout.write('1234\n')
        elif 'ss -lntup' in command:
            process.stdout.write('Netid State Recv-Q Send-QLocal Address:Port Peer Address:PortProcess\n')
            for port in range(8080,8120):
                process.stdout.write(f'tcp LISTEN 0 128 127.0.0.1:{port} *:* sample-worker pid=456\n')
        elif 'caddy validate' in command:
            process.stderr.write('invalid fixture\n')
        elif 'systemctl show' in command:
            process.stdout.write('ActiveState=active\n')
        else:
            process.stdout.write('1 0\ncpu 1 0 0 2\nMemTotal: 100\nMemAvailable: 50\n')
        process.exit(1 if 'caddy validate' in command else 0)
        return
    process.stdout.write('READY\r\n')
    while True:
        try:
            line = await process.stdin.readline()
        except asyncssh.TerminalSizeChanged:
            continue
        if not line:
            break
        if line.strip() == 'exit':
            break
        process.stdout.write('\x1b[H\x1b[2JCLEARED\x1b]7;file://localhost/work%20dir\x07')
    process.exit(0)

async def telnet(reader, writer):
    writer.write(b'TELREADY')
    await reader.readline()
    writer.close()

async def cli_smoke(executable, env, config, local, expected='*** ***'):
    async def invoke(*args, code=0):
        result = await asyncio.to_thread(subprocess.run, [executable, 'cli', *args],
                                         env=env, capture_output=True, timeout=20)
        for value in [b'\"direct\"', b'fixture-only', b'127.0.0.1']:
            assert value not in result.stdout + result.stderr
        assert result.returncode == code, (args[0], result.returncode, result.stderr)
        return json.loads(result.stdout or result.stderr)

    [entry] = await invoke('list')
    assert entry['configured']
    target = entry['id']
    known = config/'known_hosts'
    saved = known.read_bytes()
    known.unlink()
    assert (await invoke('check', target, code=1))['error'] == 'connection_failed'
    assert not known.exists()
    known.write_bytes(saved.split()[0] + b' ' + asyncssh.generate_private_key('ssh-ed25519').export_public_key())
    assert (await invoke('check', target, code=1))['error'] == 'connection_failed'
    known.write_bytes(saved)
    assert (await invoke('check', target))['ok']
    assert (await invoke('exec', target, 'cli-fixture'))['output'] == expected
    assert (await invoke('exec', target, 'caddy validate', code=1))['status'] == 1
    src, dst = local/'test src', local/'test dst'
    src.write_bytes(bytes(range(256))*1024)
    await invoke('mkdir', target, '/cli')
    await invoke('put', target, src, '/cli/a b')
    await invoke('put', target, src, '/cli/a b', code=1)
    assert (await invoke('ls', target, '/cli'))[0]['name'] == 'a b'
    await invoke('mv', target, '/cli/a b', '/cli/c')
    await invoke('get', target, '/cli/c', dst)
    assert src.read_bytes() == dst.read_bytes()
    await invoke('get', target, '/cli/c', dst, code=1)
    await invoke('rm', target, '/cli/c', code=2)
    await invoke('rm', target, '/cli/c', '--yes')
    await invoke('rmdir', target, '/cli', '--yes')
    print('CLI PASS')

async def run(root):
    local, remote = (root / name for name in ['local', 'remote'])
    for folder in [local, remote]:
        folder.mkdir()
    LocalSSH.authorized=remote/'.ssh'/'authorized_keys'
    ssh = await asyncssh.create_server(LocalSSH, '127.0.0.1', 0,
        server_host_keys=[asyncssh.generate_private_key('ssh-ed25519')], process_factory=shell,
        sftp_factory=lambda channel: asyncssh.SFTPServer(channel, chroot=str(remote)))
    auth = DummyAuthorizer()
    auth.add_user('demo', 'localtest', str(remote), perm='elradfmwMT')
    FTPHandler.authorizer = auth
    ftp = FTPServer(('127.0.0.1', 0), FTPHandler)
    threading.Thread(target=ftp.serve_forever, daemon=True).start()
    tel = await asyncio.start_server(telnet, '127.0.0.1', 0)
    failures = []
    for protocol, port in [('manager',ssh.get_port()),('direct',ssh.get_port()),('interactive',ssh.get_port()),('SSH',ssh.get_port()), ('SFTP',ssh.get_port()),
                           ('FTP',ftp.socket.getsockname()[1]), ('Telnet',tel.sockets[0].getsockname()[1]),('enroll',ssh.get_port()),('bw-enroll',ssh.get_port()),('bw-login',ssh.get_port()),('bw-ftp',ftp.socket.getsockname()[1]),
                           ('local-login',ssh.get_port()),('local-ftp',ftp.socket.getsockname()[1])]:
        if (local_build and protocol.startswith('bw-')) or (not local_build and protocol.startswith('local-')):
            continue
        if sys.argv[1:] and protocol not in sys.argv[1:]:
            continue
        config=root/protocol/('EasySSH Local' if local_build else 'EasySSH')
        config.mkdir(parents=True)
        local=config.parent/'files'
        local.mkdir()
        host = dict(Name='演示', Host='127.0.0.1', User='demo', Port=str(port), Protocol=protocol,
                    Auth='password' if local_build or protocol=='FTP' else 'agent', Local=str(local), Favorite=True)
        if protocol in ('direct','interactive'):
            host.update(Protocol='SSH', User=protocol, Auth='password')
        if protocol=='manager':
            host.update(Protocol='SSH')
            (config/'connections.json').write_text(json.dumps([
                dict(host, Name='Web'), dict(host, Name='Build', User='tester', Protocol='SFTP'),
                dict(host, Name='Stage', Favorite=False)]))
        elif protocol=='SSH':
            (config.parent/'ssh_config').write_text(f'Host imported-demo\n HostName 127.0.0.1\n User demo\n Port {port}\n')
        elif protocol not in ('enroll','bw-enroll','bw-login','bw-ftp','local-login','local-ftp'):
            (config/'connections.json').write_text(json.dumps([host]))
        executable = str(Path('target/release/EasySSH-Local.exe' if local_build else 'target/release/easyssh.exe').resolve())
        action = config.parent/'action file.txt'
        if protocol=='SFTP':
            action.write_bytes(b'LISTARY')
            executable = [executable, 'action-upload', str(action)]
        child_env=dict(os.environ, EASYSSH_NO_AGENT='1', APPDATA=str(config.parent),
                       EASYSSH_SSH_CONFIG=str(config.parent/'ssh_config'))
        if local_build:
            child_env['LOCALAPPDATA']=str(config.parent)
            child_env.pop('EASYSSH_NO_AGENT',None)
            child_env['PATH']=str(config.parent)+os.pathsep+os.environ['PATH']
            (config.parent/'bw.exe').write_bytes(b'unusable fixture')
        if protocol.startswith('bw-'):
            compiler=Path(os.environ['SystemRoot'])/'Microsoft.NET/Framework64/v4.0.30319/csc.exe'
            subprocess.run([compiler,'/nologo','/r:System.Web.Extensions.dll',
                            f'/out:{config.parent / "bw.exe"}',str(Path('tests/BitwardenStub.cs').resolve())],check=True)
            child_env.update(PATH=str(config.parent)+os.pathsep+os.environ['PATH'],
                             BW_SESSION='fixture-only', EASYSSH_BW_FIXTURE=str(config.parent),
                             BITWARDENCLI_APPDATA_DIR=str(config.parent/'bw'))
        proc = winpty.PtyProcess.spawn(executable,cwd=str(local),env=child_env,dimensions=(26,110))
        output = []
        def collect(proc, output):
            try:
                while proc.isalive():
                    output.append(proc.read())
            except EOFError:
                pass
        threading.Thread(target=collect, args=(proc,output), daemon=True).start()
        async def send(keys, expected='', delay=.35, resize=None):
            output.clear()
            if resize:
                proc.setwinsize(*resize)
            if keys:
                proc.write(keys)
            await asyncio.sleep(delay)
            deadline = asyncio.get_running_loop().time() + 5
            while True:
                text = re.sub(r'\x1b\[[0-9;?]*[a-zA-Z]', '', ''.join(output))
                if expected in text or asyncio.get_running_loop().time() >= deadline:
                    break
                await asyncio.sleep(.05)
            assert expected in text, (expected,text.strip()[-300:])
            return text
        try:
            initial=await send('', '连接中心', .8)
            if protocol=='manager':
                assert 'Build' in initial and 'Stage' in initial
                await send('d','确认删除')
                await send('\x1b[<65;10;6M')
                await send('', '确认删除', resize=(24,100))
                await send('\x1b')
                await send('\x1bOR','查看全部')
                # The second press lands on Build after Web leaves the filtered list.
                star = '\x1b[<0;4;6M\x1b[<0;4;6m'
                await send(star*2)
                narrow = await send('', 'Build', resize=(20,60))
                assert 'tester@127.0.0.1' in narrow and 'Web' not in narrow
                compact = await send('', 'Build', resize=(20,46))
                assert 'SFTP' in compact
                await send('\x1b')
                await send('/stage ssh')
                filtered = await send('', '1/1', resize=(26,110))
                assert 'Stage' in filtered and 'Build' not in filtered
                await send('\x1b')
                await send('q')
                assert not proc.isalive()
                print(protocol, 'PASS')
                continue
            if protocol=='SSH':
                assert 'imported-demo' in initial
                await send('\x06', '全选')
                await send('imported-xdemo', '没有匹配')
                await send('\x01ssh', 'imported-demo')
                await send('\x1b')
                await send('\x0e', '连接设置')
                await send('example\x1b[D')
                await send('\x1b', '连接中心')
                await send('\x1bOQ','外观设置')
                await send(' ','折线')
                await send('j ','开启')
                await send('\r','连接中心')
            if protocol.startswith('local-'):
                assert 'EasySSH Local' in initial and 'Bitwarden' not in initial
                ftp_case=protocol=='local-ftp'
                await send('n','本地保险库')
                if ftp_case:
                    await send(f'LocalFTP\t\x1b[C\x1b[C\t127.0.0.1\t\x01{port}\tdemo')
                else:
                    await send(f'Local\t\t127.0.0.1\t\x01{port}\tdirect\t\t\t ')
                await send('\x13','连接中心')
                await send('\r','连接确认')
                await send('y\r','首次登录密码')
                secret='localtest' if ftp_case else 'fixture-only'
                success='远程' if ftp_case else 'READY'
                leave='q' if ftp_case else 'exit\r'
                async def check_local_directory():
                    marker = local/'cwd-marker.txt'
                    marker.touch()
                    await send('\x1bOS','cwd-marker.txt')
                    await send('q')
                    marker.unlink()
                await send(secret+'\r',success,1)
                if not ftp_case:
                    await check_local_directory()
                await send(leave,'连接中心')
                await send('q')
                assert not proc.isalive()
                if not ftp_case:
                    await cli_smoke(executable, child_env, config, local)
                assert secret.encode() not in (config/'vault.local.enc').read_bytes()
                proc=winpty.PtyProcess.spawn(executable,cwd=str(local),env=child_env,dimensions=(26,110))
                output=[]
                threading.Thread(target=collect,args=(proc,output),daemon=True).start()
                await send('','连接中心',.8)
                if ftp_case:
                    await send('\r','明文传输')
                await send('y\r' if ftp_case else '\r',success,1)
                if not ftp_case:
                    await check_local_directory()
                await send(leave,'连接中心')
                await send('n','本地保险库')
                await send('\x1bOQ','使用已有本地凭据')
                await send('\r','使用已有凭据')
                await send('\x1b','连接中心')
                await send('q')
                assert not proc.isalive()
                print(protocol,'PASS')
                continue
            if protocol=='bw-ftp':
                await send('n','本地保险库' if local_build else '首次登录')
                await send('VaultFTP\t\x1b[C\x1b[C','FTP')
                await send(f'\t127.0.0.1\t\x01{port}\tdemo\t\x1b[D','创建新凭据')
                await send('\x13','连接中心')
                await send('\r','明文传输')
                await send('y\r','首次登录密码')
                await send('localtest\r','同步失败',1.2)
                await send('\r','明文传输',1.2)
                await send('y\r','远程',1.2)
                assert (config.parent/'calls.txt').read_text().splitlines()==['create','sync','sync','get','get']
                await send('q','连接中心')
                await send('q')
                assert not proc.isalive()
                print(protocol,'PASS')
                continue
            if protocol=='bw-login':
                await send('n','本地保险库' if local_build else '首次登录')
                await send(f'BWlogin\t\t127.0.0.1\t\x01{port}\tdirect\t\x1b[D','创建新凭据')
                await send('\t\t ','账号密码')
                await send('\x13','连接中心')
                await send('\r','连接确认')
                await send('y\r','首次登录密码')
                await send('invalid-fixture\r','SSH 拒绝')
                calls=config.parent/'calls.txt'
                assert not calls.exists()
                await send('\r','首次登录密码')
                await send('fixture-only\r','同步失败',1.2)
                await send('\r','READY',1.2)
                assert calls.read_text().splitlines()==['create','sync','sync','get','get']
                await send('exit\r','连接中心')
                await send('e','使用已有凭据')
                await send('\x1bOQ','同步后搜索')
                await send('\r','smoke')
                assert calls.read_text().splitlines()[-2:]==['sync','list']
                await send('\r','连接设置')
                await send('\x1b','连接中心')
                await send('q')
                assert not proc.isalive()
                await cli_smoke(executable, child_env, config, local)
                print(protocol,'PASS')
                continue
            if protocol=='bw-enroll':
                await send('n','本地保险库' if local_build else '首次登录')
                await send(f'BW\t\t127.0.0.1\t\x01{port}\tenroll\t\x1b[D','自动生成并同步')
                await send('\x13','连接中心')
                auth_file=LocalSSH.authorized
                before=auth_file.read_bytes() if auth_file.exists() else b''
                await send('\r','连接确认')
                await send('y\r','首次登录密码')
                await send('fixture-only\r','同步失败',1.2)
                assert not auth_file.exists() or auth_file.read_bytes()==before
                await send('\r','首次登录密码')
                await send('fixture-only\r','READY',1.2)
                assert (config.parent/'calls.txt').read_text().splitlines()==['create','sync','sync','get']
                public=json.loads((config.parent/'public.json').read_text())['sshKey']['publicKey']
                assert auth_file.read_bytes()==before+public.encode()+b'\n'
                assert not (config/'keys').exists()
                await send('exit\r','连接中心')
                await send('q')
                assert not proc.isalive()
                print(protocol,'PASS')
                continue
            if protocol=='enroll':
                await send('n','本地保险库' if local_build else '首次登录')
                await send(f'New\t\t127.0.0.1\t\x01{port}\tenroll\x13','连接中心',.9)
                auth_file=LocalSSH.authorized
                auth_file.parent.mkdir()
                auth_file.write_bytes(b'# keep existing')
                await send('\r','连接确认')
                await send('y\r','首次登录密码')
                await send('fixture-only\r','READY',1.2)
                saved=auth_file.read_bytes()
                assert saved.startswith(b'# keep existing\nssh-ed25519 ')
                assert len(list((config/'keys').glob('*.dpapi')))==1
                await send('exit\r','连接中心')
                await send('q')
                assert not proc.isalive()
                proc=winpty.PtyProcess.spawn(executable,cwd=str(local),env=child_env,dimensions=(26,110))
                output=[]
                threading.Thread(target=collect,args=(proc,output),daemon=True).start()
                await send('','连接中心',.8)
                await send('\r','READY',1.2)
                assert auth_file.read_bytes()==saved and attempts.count('enroll')==1
                await cli_smoke(executable, child_env, config, local, '*** key')
                assert auth_file.read_bytes()==saved and attempts.count('enroll')==1
                await send('exit\r','连接中心')
                await send('q')
                assert not proc.isalive()
                print(protocol,'PASS')
                continue
            await send('\r')
            if protocol in ('direct','interactive'):
                await send('y\r','登录密码',.65)
                if protocol=='direct':
                    await send('invalid-fixture\r','SSH 拒绝',.65)
                    assert attempts == ['direct']
                    attempts.clear()
                    await send('\r','登录密码',.65)
                await send('fixture-only\r','READY',.65)
                await send('exit\r','连接中心')
                assert attempts.count(protocol)==1
                await send('q')
                assert not proc.isalive()
                print(protocol, 'PASS')
                continue
            if protocol=='SFTP':
                await send('y\r','上传至',.65)
                assert not (remote/action.name).exists()
                await send('\r',delay=.65)
                assert (remote/action.name).read_bytes()==b'LISTARY'
                (remote/action.name).unlink()
            else:
                await send('y\r', {'SSH':'READY','Telnet':'TELREADY','FTP':'密码'}[protocol],.55)
            if protocol=='SSH':
                await send('clear\r','CLEARED')
                dashboard=await send('\x1b[21~','GPU')
                assert '折线图' in dashboard, dashboard[:200]
                await send('2','sample-worker')
                await send('j')
                await send('x','确认操作')
                await send('\x1b')
                assert not any('kill -TERM' in command for command in commands)
                ports=await send('3','8080')
                assert 'Recv-Q' in ports
                await send('S')
                assert commands[-1].startswith('sudo -n')
                await send('S')
                await send('5','=active')
                await send('r','未重载')
                assert any('caddy validate' in command for command in commands)
                assert not any('systemctl reload' in command for command in commands)
                await send('q','CLEARED')
                folder=remote/'work dir'
                folder.mkdir()
                action.write_bytes(b'DROP')
                await send(f'"{action}"','上传至',.8)
                assert not (folder/action.name).exists()
                await send('\r',delay=.8)
                assert (folder/action.name).read_bytes()==b'DROP'
                (folder/action.name).unlink()
                await send('q','CLEARED')
                folder.rmdir()
                await send('\x1bOS','远程')
                logfile=local/'app.log'
                logfile.write_text('FIRSTLINE\n')
                await send('\x1b[20~')
                await send('l','FIRSTLINE')
                await send(' ','暂停')
                logfile.rename(local/'app.log.1')
                logfile.write_text('22222222\n')
                await send(' ','22222222')
                await send('q','远程')
                logfile.unlink()
                (local/'app.log.1').unlink()
                await send('q','CLEARED')
                await send('exit\r','连接中心')
            elif protocol=='Telnet':
                await send('exit\r','连接中心')
            else:
                if protocol=='FTP':
                    await send('localtest\r','远程')
                sample=local/'样例 file.txt'
                sample.write_bytes(b'TEST')
                await send('\x1b[20~')
                await send('E','UTF-8')
                await send('abc\r')
                sample.write_bytes(b'EXTERNAL')
                await send('\x13','保存失败')
                assert sample.read_bytes()==b'EXTERNAL'
                sample.write_bytes(b'TEST')
                await send('\x13','已保存')
                assert sample.read_bytes()==b'abc\nTEST'
                await send('\x1bOQ','重命名')
                await send('\x1b')
                await send('\r','◆')
                await send('\x03','已复制')
                await send('\t')
                await send('\x16','传输完成',.8)
                await send('\t')
                assert (remote/sample.name).read_bytes()==b'abc\nTEST'
                (remote/sample.name).write_bytes(b'OLD')
                await send('\x1b[15~','覆盖确认')
                await send('y',delay=.8)
                assert (remote/sample.name).read_bytes()==b'abc\nTEST'
                assert not list(remote.glob('.easyssh-*'))
                sample.unlink()
                await send('\x1b[20~')
                await send('\tE','UTF-8')
                await send('XYZ')
                await send('\x13','已保存',.8)
                await send('\x1b[15~',delay=.65)
                assert sample.read_bytes()==b'XYZabc\nTEST'
                sample.unlink()
                (remote/sample.name).unlink()
                for base in [remote,local]:
                    nested=base/'tree'/'sub'
                    nested.mkdir(parents=True)
                    (nested/'note.txt').write_text('fixture')
                    await send('\x1b[20~')
                    await send('d','永久删除')
                    await send('y','DELETE')
                    await send('\x1b')
                    assert (nested/'note.txt').exists()
                    await send('d')
                    await send('y','DELETE')
                    await send('DELETE\r',delay=.8)
                    assert not (base/'tree').exists()
                    await send('\t')
                await send('q','连接中心')
                proc.setwinsize(20,60)
                await send('',delay=.2)
            await send('q')
            assert not proc.isalive()
            print(protocol, 'PASS')
        except Exception as error:
            failures.append(protocol)
            print(protocol,repr(error),repr(''.join(output)[-160:]))
        finally:
            if proc.isalive():
                proc.terminate(force=True)
    ftp.close_all()
    tel.close()
    ssh.close()
    assert not failures, failures

with tempfile.TemporaryDirectory() as directory:
    asyncio.run(run(Path(directory)))
