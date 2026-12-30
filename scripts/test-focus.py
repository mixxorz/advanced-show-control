import ctypes as c
from ctypes import wintypes as wt
import subprocess as sp
from pathlib import Path
import time, tkinter as tk, os
user = c.windll.user32
user.SetProcessDPIAware()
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
    pt=wt.POINT(65,r.bottom-41)
    assert user.ClientToScreen(hwnd,c.byref(pt))
    print('ASC dimensions',r.right,r.bottom,'GO point',pt.x,pt.y,flush=True)
    switch()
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
finally:
    p.terminate()
    print(trace()[-1700:])
