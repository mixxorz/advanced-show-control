import ctypes as c
from ctypes import wintypes as wt
import subprocess as sp
from pathlib import Path
import time, tkinter as tk, os
user = c.windll.user32
user.SetProcessDPIAware()
# Exercise Snap at 1080p on the hosted desktop only if its driver supports it.
# CDS_FULLSCREEN requests a temporary display mode without changing the registry.
def try_full_hd():
    import atexit, struct
    mode=c.create_string_buffer(220)
    struct.pack_into('<H', mode, 68, 220)
    sizes=set()
    for index in range(1000):
        if not user.EnumDisplaySettingsW(None,index,c.byref(mode)):
            break
        width,height=struct.unpack_from('<II',mode,172)
        sizes.add((width,height))
        if (width,height)==(1920,1080) and struct.unpack_from('<I',mode,168)[0]==32:
            if user.ChangeDisplaySettingsW(c.byref(mode),4)==0:
                atexit.register(user.ChangeDisplaySettingsW,None,0)
                time.sleep(2)
                break
    print('Hosted display modes checked', sorted(sizes),flush=True)
try_full_hd()
log = Path('gallery.log')
def trace():
    return log.read_text(errors='replace')
def wait(seconds):
    end = time.monotonic()+seconds
    while time.monotonic()<end:
        other.update()
        time.sleep(.02)
def owner(hwnd):
    pid=wt.DWORD()
    user.GetWindowThreadProcessId(hwnd,c.byref(pid))
    return pid.value
def check(n):
    print('GO expected',n,'events',trace().count('GO_DISPATCH'),flush=True)
    assert trace().count('GO_DISPATCH')==n
    assert trace().count('GO_DISPATCH 44444444-4444-4444-8444-444444444444')==n
def space():
    user.keybd_event(32,0,0,0)
    user.keybd_event(32,0,2,0)
    wait(.75)
def click():
    assert user.WindowFromPoint(pt)==hwnd
    assert user.SetCursorPos(pt.x,pt.y)
    wait(.15)
    user.mouse_event(2,0,0,0,0)
    wait(.08)
    user.mouse_event(4,0,0,0,0)
    wait(1)
    assert user.GetForegroundWindow()==hwnd
def switch():
    other.deiconify()
    other.lift()
    other.focus_force()
    wait(1)
    active=user.GetForegroundWindow()
    print('Switched away',active,'from ASC',hwnd,flush=True)
    assert owner(active)==os.getpid()
    assert 'ACTIVE false' in trace()
def scroll_thumb():
    user.GetDC.restype=wt.HDC
    dc=user.GetDC(0)
    pixel=c.windll.gdi32.GetPixel
    pixel.argtypes=[wt.HDC,c.c_int,c.c_int]
    try:
        where=wt.POINT(r.right-20,195)
        assert user.ClientToScreen(hwnd,c.byref(where)) and user.WindowFromPoint(where)==hwnd
        value=pixel(dc, where.x, where.y)
        assert value!=-1
        rgb=tuple((value >> i)&255 for i in [0,8,16])
        print('Scrollbar RGB',rgb,flush=True)
        return rgb[0]
    finally:
        user.ReleaseDC(0,dc)
other=tk.Tk()
other.geometry('180x80+10+30')
other.title('Focus test')
other.update()
with log.open('w') as f:
    p=sp.Popen(['target/debug/native-gallery.exe'],stdout=f,stderr=sp.STDOUT)
try:
    wait(6)
    hwnd=user.GetForegroundWindow()
    assert owner(hwnd)==p.pid,('gallery not foreground',p.pid,owner(hwnd))
    r=wt.RECT()
    assert user.GetClientRect(hwnd,c.byref(r))
    pt=wt.POINT(52,r.bottom-41)
    assert user.ClientToScreen(hwnd,c.byref(pt))
    print('ASC dimensions',r.right,r.bottom,'GO point',pt.x,pt.y,flush=True)
    user.SetCursorPos(pt.x,pt.y)
    wait(.5)
    focused=scroll_thumb()
    switch()
    dimmed=scroll_thumb()
    space()
    check(0)
    click()
    check(0)
    click()
    check(1)
    switch()
    click()
    check(1)
    space()
    check(2)
    returned=scroll_thumb()
    dpi=user.GetDpiForWindow(hwnd)
    print("Desktop",user.GetSystemMetrics(0),user.GetSystemMetrics(1),"DPI",dpi)
    outer=wt.RECT()
    user.GetWindowRect(hwnd,c.byref(outer))
    chrome=(outer.right-outer.left-r.right, outer.bottom-outer.top-r.bottom)
    # Keep requested client sizes within the available desktop, including native chrome.
    available_height=user.GetSystemMetrics(1)-chrome[1]-40
    for w,h in [(768,min(800,available_height)),(960,640),(740,640)]:
        assert user.SetWindowPos(hwnd,0,0,0,w+chrome[0],h+chrome[1],4)
        wait(.55)
        assert user.GetClientRect(hwnd,c.byref(r))
        print("Requested",w,h,"actual client",r.right,r.bottom)
        assert (r.right,r.bottom)==(w,h)
    user.keybd_event(0x5B,0,0,0)
    user.keybd_event(0x25,0,0,0)
    user.keybd_event(0x25,0,2,0)
    user.keybd_event(0x5B,0,2,0)
    wait(1.4)
    user.GetClientRect(hwnd,c.byref(r))
    user.GetWindowRect(hwnd,c.byref(outer))
    print("After Windows+Left",r.right,r.bottom,"frame",outer.left,outer.top,outer.right,outer.bottom)
    if user.GetSystemMetrics(0)==1920 and user.GetSystemMetrics(1)==1080:
        assert 740<=r.right<=960 and r.bottom>800
    print("All activation and scrollbar checks complete")
    assert focused>40 and 0<dimmed<focused and returned==focused
finally:
    p.terminate()
    print(trace()[-1700:])
