"""Select one synthetic multi-homed LV1 in ASC's native Windows chooser."""
import ctypes, json, os, socket, struct, sys, threading, time
from ctypes import wintypes as wt
from pathlib import Path
def field(value):
    b = value.encode()+b'\0'
    return b+bytes(-len(b)%4)
def frame(addr, tags, value):
    b = field(addr)+field(','+tags)+value
    return struct.pack('>III',len(b),2,0)+b

lan = sys.argv[1]
tcp = socket.socket()
tcp.bind((lan, 0))
tcp.listen()
port = tcp.getsockname()[1]
udp = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
udp.setsockopt(socket.IPPROTO_IP,socket.IP_MULTICAST_TTL,0)
udp.setsockopt(socket.IPPROTO_IP,socket.IP_MULTICAST_LOOP,1)
successful = threading.Event()
def send():
    end = time.time()+18
    while time.time()<end and not successful.is_set():
        for nic, address in [(sys.argv[2],'127.0.0.1'), (lan,lan)]:
            packet=b''.join(map(field,['/zDNS',',sssis','_waveslv113._tcp','console-a','Demo LV1']))+struct.pack('>i',port)+field(address)
            udp.setsockopt(socket.IPPROTO_IP,socket.IP_MULTICAST_IF,socket.inet_aton(nic))
            udp.sendto(packet,('225.1.1.1',13337))
        time.sleep(.28)
def respond():
    while True:
        conn, _ = tcp.accept()
        data = conn.recv(2048)
        if not data:
            print('Latency probe received at',conn.getsockname(),flush=True)
            conn.close()
            continue
        print('Control handshake received at',conn.getsockname(),data[12:22],flush=True)
        assert b'/handshake' in data
        conn.sendall(frame('/handshake','i',struct.pack('>i',1))+frame('/Notify/SceneList','iis',struct.pack('>ii',1,0)+field('Studio Intro')))
        successful.set()
        for _ in range(24):
            time.sleep(.25)
            conn.sendall(frame('/ping','i',struct.pack('>i',1)))
        return
threading.Thread(target=send,daemon=True).start()
threading.Thread(target=respond,daemon=True).start()
time.sleep(4)
user=ctypes.windll.user32
user.SetProcessDPIAware()
hwnd=user.GetForegroundWindow()
pid=wt.DWORD()
user.GetWindowThreadProcessId(hwnd,ctypes.byref(pid))
assert pid.value==int(os.environ['ASC_PID']),('wrong foreground process',pid.value)
r=wt.RECT()
assert user.GetClientRect(hwnd,ctypes.byref(r))
pt=wt.POINT(r.right//2-110, r.bottom//2+40)
assert user.ClientToScreen(hwnd,ctypes.byref(pt))
print('Clicking synthetic row',pt.x,pt.y, 'client',r.right,r.bottom,flush=True)
assert user.WindowFromPoint(pt)==hwnd
assert user.SetCursorPos(pt.x,pt.y)
time.sleep(.25)
assert user.GetForegroundWindow()==hwnd
user.mouse_event(2,0,0,0,0)
time.sleep(.1)
user.mouse_event(4,0,0,0,0)
assert successful.wait(6)
time.sleep(2)
config=Path(os.environ['APPDATA'])/'com.advancedshowcontrol.app'/'settings.json'
result=json.loads(config.read_text(encoding='utf-8-sig'))['lastConnectedLv1']
print('Remembered after connection',result)
assert result['uuid']=='console-a' and result['address']==lan and result['port']==port
