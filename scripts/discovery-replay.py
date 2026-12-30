"""Synthetic LV1 sender. Observe only ASC's UDP bind and local latency checks."""
import socket, struct, time, ctypes, select

def field(s):
    raw = s.encode() + b'\0'
    return raw + bytes(-len(raw) % 4)

def listening():
    size = ctypes.c_ulong(65536)
    table = ctypes.create_string_buffer(size.value)
    assert ctypes.windll.iphlpapi.GetUdpTable(table, ctypes.byref(size), False) == 0
    count = struct.unpack_from('<I',table)[0]
    return any(struct.unpack_from('>H',table,8+8*i)[0] == 13337 for i in range(count))

tcp = socket.socket()
tcp.bind(('127.0.0.1', 0))
tcp.listen()
udp = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
udp.setsockopt(socket.IPPROTO_IP, socket.IP_MULTICAST_TTL, 0)
udp.setsockopt(socket.IPPROTO_IP, socket.IP_MULTICAST_LOOP, 1)
packet = (b''.join(map(field, ['/zDNS', ',sssis', '_waveslv113._tcp', 'replay-01', 'Studio Test']))
          + struct.pack('>i', tcp.getsockname()[1]) + field('127.0.0.1'))
start = time.monotonic()
while listening() and time.monotonic()-start < 4:
    time.sleep(.03)
while not listening() and time.monotonic()-start < 11:
    time.sleep(.03)
assert listening(), "no discovery listener"
start = time.monotonic()
last = False
# Same packet, 5 s period. First send between listens, then realign into next window.
schedule = [2.5, 7.5, 12.5, 17.5, 20.4, 25.4]
hits=[]
while (t:=time.monotonic()-start) < 28:
    active = listening()
    if active != last:
        print(round(t,2), 'listener',active,flush=True)
        last = active
    if schedule and t >= schedule[0]:
        schedule.pop(0)
        udp.sendto(packet,('225.1.1.1',13337))
        print(round(t,2), 'announcement', 'bound' if active else 'unbound',flush=True)
    if select.select([tcp],[],[],.025)[0]:
        peer,_ = tcp.accept()
        peer.close()
        hits.append(t)
        print(round(t,2),'ASC automatic latency probe',flush=True)
print('probe counts between / aligned',sum(t<20 for t in hits),sum(t>=20 for t in hits))
