# Argus frame reader: holds the newest frame of the portal's screen stream in memory.
# argv: <pipewire fd (already inherited)> <node id>
# Protocol: each line "snap" on stdin → one JSON header line + raw pixel bytes on stdout.
import json, sys, threading, time
import gi
gi.require_version('Gst', '1.0')
from gi.repository import Gst, GLib

Gst.init(None)
fd, node = int(sys.argv[1]), int(sys.argv[2])
# keepalive-time re-sends the last frame when the screen is still, so a frame always exists.
pipe = Gst.parse_launch(
    f'pipewiresrc fd={fd} path={node} always-copy=true keepalive-time=500 do-timestamp=true '
    '! video/x-raw ! fakesink name=s sync=false async=false enable-last-sample=true')
sink = pipe.get_by_name('s')
errors = []

def on_msg(_bus, msg):
    if msg.type == Gst.MessageType.ERROR:
        err, dbg = msg.parse_error()
        errors.append(f'{err.message} ({dbg})')
    return True

bus = pipe.get_bus()
bus.add_signal_watch()
bus.connect('message', on_msg)
pipe.set_state(Gst.State.PLAYING)
loop = GLib.MainLoop()
threading.Thread(target=loop.run, daemon=True).start()

out = sys.stdout.buffer

def reply(header, data=b''):
    out.write((json.dumps(header) + '\n').encode())
    out.write(data)
    out.flush()

for line in sys.stdin:
    if line.strip() != 'snap':
        continue
    sample = None
    deadline = time.time() + 3
    while time.time() < deadline and not errors:
        sample = sink.get_property('last-sample')
        if sample is not None:
            break
        time.sleep(0.03)
    if sample is None:
        reply({'err': errors[-1] if errors else 'no frame from the screen stream'})
        continue
    st = sample.get_caps().get_structure(0)
    w, h = st.get_value('width'), st.get_value('height')
    buf = sample.get_buffer()
    ok, info = buf.map(Gst.MapFlags.READ)
    if not ok:
        reply({'err': 'could not map frame'})
        continue
    try:
        data = bytes(info.data)
    finally:
        buf.unmap(info)
    reply({'w': w, 'h': h, 'fmt': st.get_value('format'), 'stride': len(data) // h, 'len': len(data)}, data)

pipe.set_state(Gst.State.NULL)
