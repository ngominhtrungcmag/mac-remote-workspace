"""Disposable loopback-only NLA fixture. Arguments: helper binary, compiled loopback.c."""
import hashlib, secrets, socket, ssl, struct, subprocess, sys, tempfile

def field(b):
    return struct.pack('<H',len(b))+b

from pathlib import Path
def reject_unsafe_share():
    with tempfile.TemporaryDirectory() as home:
        root=Path(home)/'Share'
        def reject(option):
            result=subprocess.run([str(Path(sys.argv[1]).resolve()),'--live'],cwd=home,
                env={'HOME':home},input=field(b'127.0.0.1')+struct.pack('<HB',1,option),
                capture_output=True,timeout=3)
            assert result.returncode and result.stdout==b'E\x04' and not result.stderr
        reject(4)
        root.mkdir(mode=0o700)
        reject(4)
        root.rmdir()
        target=Path(home)/'other'
        target.mkdir(mode=0o500)
        root.symlink_to(target)
        reject(4)
        root.unlink()
        root.mkdir(mode=0o500)
        Path(home).chmod(0o755)
        reject(4)
        print('Rejected missing, writable, symlinked or non-private snapshots')

def run(size=None, invalid=False, monitors=0, bad_resize=None, bad_layout=None, gateway=False, options=0,clipboard=False,bad_clip=None,share=False):
    # Capture key material in memory only; the peer never receives a file path.
    pem=subprocess.check_output(['openssl','req','-x509','-newkey','rsa:2048','-nodes',
        '-keyout','-','-out','-','-days','1','-subj','/CN=localhost'],stderr=subprocess.DEVNULL)
    cert=pem[pem.index(b'-----BEGIN CERTIFICATE-----'):]
    fingerprint=hashlib.sha256(ssl.PEM_cert_to_DER_cert(cert.decode())).digest()
    password=secrets.token_hex(16).encode()
    with socket.socket() as listener, tempfile.TemporaryDirectory() as home:
        listener.bind(('127.0.0.1',0))
        listener.listen(1)
        listener.settimeout(5)
        root=Path(home)/'Share'
        if share:
            root.mkdir()
            (root/'test').write_bytes(b'example')
            (root/'test').chmod(0o400)
            (Path(home)/'secret').write_bytes(b'outside')
            (Path(home)/'secret').chmod(0o400)
            (root/'link').symlink_to('../secret')
            (root/'escape').symlink_to('..')
            root.chmod(0o500)
        env={'HOME':home, 'HTTPS_PROXY':'http://127.0.0.1:1', 'https_proxy':'http://127.0.0.1:1'}
        with subprocess.Popen([str(Path(sys.argv[1]).resolve()),'--live'],cwd=home,env=env,stdin=subprocess.PIPE,stdout=subprocess.PIPE) as client:
            try:
                endpoint=field(b'127.0.0.1')+struct.pack('<H',listener.getsockname()[1])
                client.stdin.write(field(b'pc.invalid')+struct.pack('<HB',3389,16)+endpoint
                                   if gateway else endpoint+bytes([options|int(clipboard)|(4 if share else 0)]))
                client.stdin.flush()
                conn,_=listener.accept()
                with conn,subprocess.Popen([sys.argv[2],str(conn.fileno()),str(3 if gateway else monitors),str(int(clipboard)),str(2 if options&64 else int(share)),str(int(bool(options&2)))],stdin=subprocess.PIPE,
                        pass_fds=(conn.fileno(),),env={'HOME':home,'WLOG_LEVEL':'OFF'},stdout=subprocess.PIPE,stderr=subprocess.DEVNULL) as peer:
                    conn.close()
                    try:
                        peer.stdin.write(password+b'\n'+pem)
                        peer.stdin.close()
                        def expect(tag):
                            b=client.stdout.read(1)
                            if b==b'E': raise RuntimeError('helper status',client.stdout.read(1),peer.poll())
                            assert b==tag, (tag,b,peer.poll())
                        expect(b'G' if gateway else b'T')
                        assert client.stdout.read(32)==fingerprint
                        print('TLS fingerprint matched',flush=True)
                        if gateway:
                            response=b'A'+field(b'LAB')+field(b'gwuser')+field(password) if gateway=='approve' else b'Q'
                            client.stdin.write(response)
                            client.stdin.flush()
                            assert peer.wait(timeout=5)==(12 if gateway=='approve' else 0),peer.returncode
                            assert client.wait(timeout=5)!=0
                            status=client.stdout.read()
                            assert status[:1]==b'E' and len(status)==2
                            if gateway=='reject': assert status==b'E\x03'
                            print('Gateway TLS and authorization ordering:',gateway)
                            return
                        if size is None:
                            client.stdin.write(b'Q')
                            client.stdin.flush()
                            assert client.stdout.read(2)==b'E\x03'
                            assert client.wait(timeout=5)!=0
                            print('Certificate rejection stopped sign-in')
                            return
                        client.stdin.write(struct.pack('<cHH',b'A',*size))
                        if invalid:
                            # Keep stdin open: rejection must not wait for any credential bytes.
                            client.stdin.flush()
                            assert client.wait(timeout=5)!=0
                            assert client.stdout.read(2)==b'E\x04'
                            print('Invalid geometry rejected before credentials',size)
                            return
                        client.stdin.write(field(b'LAB')+field(b'tester')+field(password))
                        client.stdin.flush()
                        expect(b'C')
                        print('NLA connected',flush=True)
                        expect(b'F')
                        w,h=struct.unpack('<HH',client.stdout.read(4))
                        negotiated=struct.unpack('<HH',peer.stdout.read(4))
                        assert negotiated==(w,h)==size, (negotiated,(w,h),size)
                        frame=client.stdout.read(w*h*4)
                        assert len(frame)==w*h*4 and frame[:4]==bytes.fromhex('2256abff'),frame[:4]
                        print('Decoded BGRA tile',w,h,flush=True)
                        if options&64:
                            expect(b'J')
                            assert client.stdout.read(12)==b'\x08\0\0\0%PDF-1.7'
                            client.stdin.write(b'Z')
                            client.stdin.flush()
                        dual=monitors==2
                        if monitors:
                            expect(b'S')
                            if dual: expect(b'V')
                            # The peer rejects any layout above its area or count limit.
                            client.stdin.write(struct.pack('<cHH',b'R',2560,1600))
                            client.stdin.write(struct.pack('<cHH',b'L',1280,1600))
                            if not dual: client.stdin.write(struct.pack('<cHH',b'L',1024,768))
                        if dual or bad_layout:
                            client.stdin.write(struct.pack('<cHH',b'L',*(bad_layout or (1024,768))))
                        else:
                            client.stdin.write(struct.pack('<cHH',b'R',*(bad_resize or (1440,960))))
                        client.stdin.flush()
                        if bad_resize or bad_layout:
                            assert client.stdout.read(2)==b'E\x04'
                            assert client.wait(timeout=5)!=0
                            print('Rejected invalid geometry',bad_resize or bad_layout)
                            return
                        offset=1024 if dual else 0
                        if monitors:
                            # Reactivation can deliver a blank framebuffer before repaint.
                            for _ in range(2):
                                expect(b'F')
                                w,h=struct.unpack('<HH',client.stdout.read(4))
                                assert (w,h)==((2048,768) if dual else (1440,960)), (w,h)
                                frame=client.stdout.read(w*h*4)
                                assert len(frame)==w*h*4
                                if frame[offset*4:offset*4+4]==bytes.fromhex('2256abff'): break
                            else: raise AssertionError('No repaint after resize')
                            print('Display Control resize and repaint',w,h,flush=True)
                        if bad_clip:
                            client.stdin.write(b'P'+bad_clip)
                            client.stdin.flush()
                            assert client.stdout.read(2)==b'E\x04'
                            assert client.wait(timeout=5)!=0
                            print('Rejected invalid clipboard input')
                            return
                        def get_text(expected, image=False):
                            client.stdin.write(b'J' if image else b'G')
                            client.stdin.flush()
                            expect(b'I' if image else b'B')
                            length,=struct.unpack('<I',client.stdout.read(4))
                            assert length==len(expected) and client.stdout.read(length)==expected
                        if clipboard:
                            assert peer.stdout.read(1)==b'L'
                            get_text('中🚀'.encode())
                        text='é😃'.encode()
                        client.stdin.write(b'P'+struct.pack('<I',len(text))+text)
                        client.stdin.flush()
                        if clipboard:
                            assert peer.stdout.read(1)==b'L'
                        get_text(b'')  # malformed UTF-16 or disabled channel
                        if clipboard:
                            maximum=b'x'*65536
                            client.stdin.write(b'P'+struct.pack('<I',len(maximum))+maximum)
                            client.stdin.flush()
                            assert peer.stdout.read(1)==b'L'
                            get_text(maximum)
                        # Start watching after a text offer: the old content must not trigger W.
                        dib=struct.pack('<IiiHHIIiiii',40,1,1,1,32,0,4,0,0,0,0)+bytes([1,2,3,0])
                        client.stdin.write(b'A\x78\x56\x34\x12I'+struct.pack('<I',len(dib))+dib)
                        client.stdin.flush()
                        if clipboard:
                            assert peer.stdout.read(1)==b'I'
                            get_text(dib,image=True)
                            get_text(b'',image=True) # invalid remote width
                            client.stdin.write(b'P'+struct.pack('<I',len(text))+text)
                            client.stdin.flush()
                            expect(b'W')
                            assert client.stdout.read(4)==b'\x78\x56\x34\x12'
                            get_text('中🚀'.encode())
                            get_text(b'') # timeout
                            get_text(b'') # no second wire request until late response drains
                            client.stdin.write(b'P'+struct.pack('<I',len(text))+text)
                        else:
                            get_text(b'',image=True)
                        client.stdin.write(b'X')
                        print('Unicode, watch, explicit DIB and timeout checks' if clipboard else 'Clipboard disabled',flush=True)
                        for flags in (0x0588, 0x0478):
                            client.stdin.write(struct.pack('<cHHH', b'M', flags, offset+75, 64))
                        client.stdin.write(struct.pack('<cHHcHHH',b'K',0,0x1e,b'M',0x800,offset+75,64))
                        client.stdin.flush()
                        assert peer.wait(timeout=5)==0
                        if share:
                            assert (root/'test').read_bytes()==b'example'
                            print('Read-only share, mutation and escape checks passed')
                        if monitors==2:
                            status=client.stdout.read(2)
                            assert status==b'E\x06',status
                            print('Abrupt transport loss classified for retry')
                        print('Keyboard, pointer and horizontal scroll received')
                    finally:
                        peer.kill()
            finally:
                client.kill()
                if share: root.chmod(0o700)

if __name__=='__main__':
    for options in (b'\x11', b'\x10'+field(b'|local')+b'\xbb\x01',
                    b'\x10'+field(b'127.0.0.1')+b'\0\0', b'\x10'+field(b'')):
        result=subprocess.run([sys.argv[1],'--live'],input=field(b'127.0.0.1')+b'\x3d\x0d'+options,
                              capture_output=True,timeout=5)
        assert result.returncode and result.stdout==b'E\x04' and not result.stderr
    reject_unsafe_share()
    run((1280,800),share=True)
    run((1280,800),options=2)
    run((1280,800),options=128)
    run((1280,800),options=64)
    print('Virtual PDF printer announced, received and discarded a test payload')
    run((1280,800),options=10,clipboard=True,share=True)
    run(gateway='reject')
    run(gateway='approve')
    run((1280,800),monitors=1,options=8)
    run()
    run((1280,900),invalid=True)
    run((1280,800),monitors=1)
    run((1280,800),monitors=2)
    for layout in ((1282,768),(641,480),(640,481)):
        run((1280,800),bad_layout=layout)
    run((1280,800),monitors=1,clipboard=True)
    run((1280,800),clipboard=True,bad_clip=struct.pack('<I',65537))
    run((1280,800),clipboard=True,bad_clip=struct.pack('<I',2)+b'\xc0\x80')
    run((1280,800),bad_resize=(641,480))
    run((1280,800),bad_resize=(2560,1601))
    for size in ((1280,800),(1600,900),(1920,1080),(2560,1440)):
        run(size)
