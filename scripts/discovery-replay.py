"""Synthetic LV1 sender. Observe only ASC's UDP bind and local latency checks."""
import os, socket, struct, time, ctypes, select, sys

def field(s):
    raw = s.encode() + b'\0'
    return raw + bytes(-len(raw) % 4)

def listening():
    size = ctypes.c_ulong(65536)
    table = ctypes.create_string_buffer(size.value)
    assert ctypes.windll.iphlpapi.GetExtendedUdpTable(table, ctypes.byref(size), False, 2, 1, 0) == 0
    count = struct.unpack_from('<I',table)[0]
    return any(struct.unpack_from('>H',table,8+12*i)[0] == 13337 and
               struct.unpack_from('<I',table,12+12*i)[0] == int(os.environ['ASC_PID']) for i in range(count))

tcp = socket.socket()
tcp.bind(('127.0.0.1', 0))
tcp.listen()
udp = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
udp.setsockopt(socket.IPPROTO_IP, socket.IP_MULTICAST_TTL, 0)
udp.setsockopt(socket.IPPROTO_IP, socket.IP_MULTICAST_LOOP, 1)
packet = (b''.join(map(field, ['/zDNS', ',sssis', '_waveslv113._tcp', 'replay-01', 'Studio Test']))
          + struct.pack('>i', tcp.getsockname()[1]) + field('127.0.0.1'))
start = time.monotonic()
# Normal heartbeat, old blind phase. Pause ten seconds to let the row expire.
schedule = [2.5, 7.5, 17.5]
hits=[]
samples=0
while (t:=time.monotonic()-start) < 21:
    if sys.platform == "win32": assert listening(), f"UDP listener disappeared after {t} seconds"
    samples+=1
    if schedule and t >= schedule[0]:
        schedule.pop(0)
        for ip in sys.argv[1:]:
            udp.setsockopt(socket.IPPROTO_IP, socket.IP_MULTICAST_IF, socket.inet_aton(ip))
            for _ in range(2):
                try:
                    udp.sendto(packet, ('225.1.1.1', 13337))
                except OSError as error:
                    if sys.platform != 'darwin' or error.errno != 65:
                        raise
                    print('Host Mac blocked multicast sender. Testing loopback UDP decoding only.')
                    udp.sendto(packet, ('127.0.0.1', 13337))
            print(round(t,2), 'duplicate announcement', ip,flush=True)
    if select.select([tcp],[],[],.025)[0]:
        peer,_ = tcp.accept()
        peer.close()
        hits.append(t)
        print(round(t,2),'ASC automatic latency probe',flush=True)
print('Timed samples',samples,'probe times',hits)
assert len(hits)==2 and 2.4<hits[0]<4.5 and 17.4<hits[1]<19.5, hits
