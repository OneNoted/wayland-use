"""Record real window captures and reconstruct the notes from actual app events."""
import array
import json
import math
from pathlib import Path
import subprocess as sp
import time
import wave

from desktop import ROOT, launch, runner, state, watch


def history(name):
    return [json.loads(row) for row in Path(f"/tmp/{name}.jsonl").read_text().splitlines()]


def score(start, length, notes, waves):
    # Generate only the audio of the fixture. Never open a live audio device.
    rate = 24000
    audio = [0.] * (rate*length)
    pitches = [659.255, 523.251, 440., 391.995, 329.628, 261.626]
    first = next(t for t, action, *_ in notes if action == "transport")
    for step in range(48):
        t = first + step * 30/112
        if t - start >= length:
            break
        blend = .5
        for ts, action, *params in waves:
            if ts < t and action == "slider":
                blend = params[2]
        for ts, action, *params in notes:
            if ts > t or action != "note" or params[0] != step % 12:
                continue
            offset = round((t-start)*rate)
            freq = pitches[params[1]]
            for i in range(min(rate, len(audio) - offset)):
                s = i/rate
                phase = math.tau*s*freq
                tone = math.sin(phase) + blend*.31*math.sin(phase*2) + .11*math.sin(phase*3)
                env = min(s*160, 1)*math.exp(-5.4*s)*min(1, (len(audio)-offset-i)/(rate*.18))
                audio[offset+i] += tone*env
    peak = max(map(abs, audio))
    samples = array.array("h", (int(a / peak * 24576) for a in audio))
    with wave.open("/tmp/score.wav", "wb") as file:
        file.setparams((1, 2, rate, len(samples), "NONE", ""))
        file.writeframes(samples.tobytes())


length = 8
examples = ROOT.parent.parent / "examples" / "duet"
ids, baseline = launch({"Tide": "wave", "Pulse": "pads"}, "../../examples/duet/instrument.py")
watcher = watch([ids["Tide"], ids["Pulse"]], "--record", "/tmp/pictures.mp4", "--seconds", str(length))
start = time.monotonic()
time.sleep(.35)
programs = []
for title, name in (("Tide", "Ada"), ("Pulse", "Lin")):
    programs.append(sp.Popen([*runner(ids[title], "--name", name), str(examples / (title.lower() + ".js"))]))
time.sleep(3)
sp.run(["grim", "-g", "932,8 338x430", "/out/preview.png"], check=True)
for p in programs:
    assert p.wait(timeout=12) == 0
assert watcher.wait(timeout=12) == 0, watcher.stderr.read()
assert state() == baseline
waves, notes = history("Tide"), history("Pulse")
assert len(notes) == 19 and len(waves) == 15, (notes, waves)
score(start, length, notes, waves)
# Choose the fixed fast AAC coder. The iterative coder can stall on
# particular combinations of overlapping tones and leading silence.
sp.run(["ffmpeg", "-v", "error", "-i", "/tmp/pictures.mp4", "-i", "/tmp/score.wav",
        "-c:v", "copy", "-c:a", "aac", "-aac_coder", "fast", "-b:a", "96k",
        "-movflags", "+faststart", "/out/duet.mp4"], check=True, timeout=10)
print("PASS  both app histories, foreground, and demo recording")
