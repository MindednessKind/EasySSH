import asyncio, json, logging, os, re, tempfile, threading
from pathlib import Path
import asyncssh, winpty
from pyftpdlib.authorizers import DummyAuthorizer
from pyftpdlib.handlers import FTPHandler
from pyftpdlib.servers import FTPServer

logging.disable(logging.CRITICAL)
commands = []
attempts = []

class LocalSSH(asyncssh.SSHServer):
    def begin_auth(self, username):
        self.user = username
        return username in ('direct', 'interactive')

    def password_auth_supported(self):
        return self.user == 'direct'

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
        if 'ps -eo' in command:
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

async def run(root):
    local, remote = (root / name for name in ['local', 'remote'])
    for folder in [local, remote]:
        folder.mkdir()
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
    for protocol, port in [('direct',ssh.get_port()),('interactive',ssh.get_port()),('SSH',ssh.get_port()), ('SFTP',ssh.get_port()),
                           ('FTP',ftp.socket.getsockname()[1]), ('Telnet',tel.sockets[0].getsockname()[1])]:
        config=root/protocol/'EasySSH'
        config.mkdir(parents=True)
        local=config.parent/'files'
        local.mkdir()
        host = dict(Name='演示', Host='127.0.0.1', User='demo', Port=str(port), Protocol=protocol,
                    Auth='password' if protocol=='FTP' else 'agent', Local=str(local), Favorite=True)
        if protocol in ('direct','interactive'):
            host.update(Protocol='SSH', User=protocol, Auth='password')
        if protocol=='SSH':
            (config.parent/'ssh_config').write_text(f'Host imported-demo\n HostName 127.0.0.1\n User demo\n Port {port}\n')
        else:
            (config/'connections.json').write_text(json.dumps([host]))
        executable = str(Path('target/release/easyssh.exe').resolve())
        action = config.parent/'action file.txt'
        if protocol=='SFTP':
            action.write_bytes(b'LISTARY')
            executable = [executable, 'action-upload', str(action)]
        proc = winpty.PtyProcess.spawn(executable,cwd=str(local),
                env=dict(os.environ, APPDATA=str(config.parent), EASYSSH_SSH_CONFIG=str(config.parent/'ssh_config')), dimensions=(26,110))
        output = []
        def collect(proc, output):
            try:
                while proc.isalive():
                    output.append(proc.read())
            except EOFError:
                pass
        threading.Thread(target=collect, args=(proc,output), daemon=True).start()
        async def send(keys, expected='', delay=.35):
            output.clear()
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
