import signal

from evdev import UInput

with UInput(name="test keyboard"):
    signal.pause()
