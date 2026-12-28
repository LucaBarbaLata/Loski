"""Loski's graphics-card voice (talking back, beta): Chatterbox on an NVIDIA
card, saying what Loski sends it.

It only listens on Loski's own Docker network:

  POST /say    {"text": ...} -> a 16-bit mono WAV; wakes the voice if needed
  POST /wake   gets the voice ready: someone who may talk to Loski is there
  POST /rest   nobody's there: the graphics card is given back whole
  GET  /health how the voice is: resting, loading, ready or dozing (503 only
               on the very first start, while the 3 GB model downloads)

The model runs in a process of its own (the worker), so ending it frees all
the memory it had, on the card and off it. In between, when nobody has talked
to Loski for a few minutes, the model dozes: it waits in ordinary memory,
leaving the card to games, and is back in two or three seconds.
"""

import io
import json
import os
import struct
import subprocess
import sys
import threading
import time
import wave
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

PORT = int(os.environ.get("PORT", "8800"))
# A little calmer than Chatterbox's default, which can get dramatic.
EXAGGERATION = float(os.environ.get("EXAGGERATION", "0.35"))
CFG_WEIGHT = float(os.environ.get("CFG_WEIGHT", "0.5"))
# Seconds without a line to say before the model leaves the graphics card.
DOZE_AFTER = float(os.environ.get("DOZE_AFTER", "300"))
# Seconds without a word from Loski (it asks how the voice is every minute)
# before the voice rests by itself.
LOST_AFTER = float(os.environ.get("LOST_AFTER", "300"))
# Loski's lines are short; anything longer is cut.
MAX_TEXT = 300
# Left once the model has loaded: from then on it's here to load again.
LOADED_BEFORE = Path(os.environ.get("HF_HOME", "/models")) / "loski-loaded"


class Voice:
    """The worker, started and ended as it's needed."""

    def __init__(self):
        # Held while the worker is busy; one thing at a time on the card.
        self.busy = threading.Lock()
        self.worker = None
        self.state = "resting" if LOADED_BEFORE.exists() else "first load"
        self.last_line = time.monotonic()
        self.last_word = time.monotonic()

    def ask(self, **what):
        """Sends the worker something to do, and returns what it answers."""
        self.worker.stdin.write(json.dumps(what).encode() + b"\n")
        self.worker.stdin.flush()
        size = self.worker.stdout.read(4)
        if len(size) < 4:
            raise RuntimeError("the model stopped")
        size = struct.unpack("<i", size)[0]
        if size < 0:
            raise RuntimeError("the model couldn't do that")
        return self.worker.stdout.read(size)

    def _wake(self):
        if self.worker and self.worker.poll() is None:
            if self.state == "dozing":
                self.ask(do="wake")
                self.state = "ready"
            return
        started = time.monotonic()
        if self.state != "first load":
            self.state = "loading"
        env = dict(os.environ)
        if LOADED_BEFORE.exists():
            # Everything's here: no asking Hugging Face for something newer.
            env["HF_HUB_OFFLINE"] = "1"
        self.worker = subprocess.Popen(
            [sys.executable, "-I", __file__, "worker"],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            env=env,
        )
        # Until it has loaded, the model may not be whole: if it doesn't, the
        # next try downloads what's missing.
        LOADED_BEFORE.unlink(missing_ok=True)
        self.ask(do="wake")
        LOADED_BEFORE.touch()
        self.state = "ready"
        print(f"Loski's voice is ready ({time.monotonic() - started:.0f} s)", flush=True)

    def _end(self):
        worker, self.worker = self.worker, None
        if self.state != "first load":
            self.state = "resting"
        if worker:
            worker.kill()
            worker.wait()

    def wake(self):
        with self.busy:
            try:
                self._wake()
                self.last_line = time.monotonic()
            except Exception:
                self._end()
                raise

    def say(self, text):
        with self.busy:
            try:
                self._wake()
                return self.ask(do="say", text=text)
            except Exception:
                self._end()
                raise
            finally:
                self.last_line = time.monotonic()

    def rest(self):
        with self.busy:
            if self.worker:
                self._end()
                print("Loski's voice rests, the graphics card is free", flush=True)

    def look_after(self):
        """Dozes and rests by itself, when nothing's asked of it."""
        while True:
            time.sleep(5)
            now = time.monotonic()
            if self.worker and now - self.last_word > LOST_AFTER:
                self.rest()
            elif self.state == "ready" and now - self.last_line > DOZE_AFTER:
                with self.busy:
                    if self.state != "ready" or time.monotonic() - self.last_line <= DOZE_AFTER:
                        continue
                    try:
                        self.ask(do="doze")
                        self.state = "dozing"
                        print("Loski's voice dozes, off the graphics card", flush=True)
                    except Exception as e:
                        print(f"Loski's voice couldn't doze: {e}", flush=True)
                        self._end()


voice = None


class Handler(BaseHTTPRequestHandler):
    def do_GET(self):
        voice.last_word = time.monotonic()
        if self.path != "/health":
            return self.answer(404, b"{}")
        first = voice.state == "first load"
        self.answer(503 if first else 200, json.dumps({"state": voice.state}).encode())

    def do_POST(self):
        voice.last_word = time.monotonic()
        try:
            length = min(int(self.headers.get("Content-Length", "0")), 4096)
            sent = json.loads(self.rfile.read(length) or b"{}")
        except (ValueError, json.JSONDecodeError):
            return self.answer(400, b'{"error": "bad request"}')
        if voice.state == "first load":
            return self.answer(503, b'{"state": "first load"}')
        try:
            if self.path == "/wake":
                # It takes a while; Loski doesn't wait for it.
                threading.Thread(target=self.wake, daemon=True).start()
                self.answer(202, b"{}")
            elif self.path == "/rest":
                voice.rest()
                self.answer(200, b"{}")
            elif self.path == "/say":
                text = str(sent.get("text", "")).strip()[:MAX_TEXT]
                if not text:
                    return self.answer(400, b'{"error": "nothing to say"}')
                self.answer(200, voice.say(text), "audio/wav")
            else:
                self.answer(404, b"{}")
        except BrokenPipeError:
            pass
        except Exception as e:
            print(f"Loski's voice had trouble: {e}", flush=True)
            self.answer(500, b'{"error": "the voice had trouble"}')

    @staticmethod
    def wake():
        try:
            voice.wake()
        except Exception as e:
            print(f"Loski's voice couldn't load: {e}", flush=True)

    def answer(self, status, body, kind="application/json"):
        self.send_response(status)
        self.send_header("Content-Type", kind)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *args):
        pass


def worker():
    """The model, in a process of its own: a line of JSON in, a size and that
    many bytes out (-1: that didn't work)."""
    # What the libraries print goes to the log, not among the answers.
    out = os.fdopen(os.dup(1), "wb")
    os.dup2(2, 1)

    import ctypes
    import gc

    started = time.monotonic()
    import numpy as np
    import torch
    from chatterbox.tts import ChatterboxTTS

    def answer(body=b""):
        out.write(struct.pack("<i", len(body)) + body)
        out.flush()

    def tidy():
        """Gives back what's no longer used, on the card and off it."""
        gc.collect()
        torch.cuda.empty_cache()
        ctypes.CDLL(None).malloc_trim(0)

    def move(model, device):
        for part in (model.t3, model.s3gen, model.ve):
            part.to(device)
        model.conds = model.conds.to(device)
        model.device = device
        tidy()

    def generate(model, text):
        with torch.inference_mode():
            spoken = model.generate(text, exaggeration=EXAGGERATION, cfg_weight=CFG_WEIGHT)
        # What it worked with is given back; the model itself stays.
        samples = spoken.squeeze(0).cpu().numpy()
        torch.cuda.empty_cache()
        pcm = (np.clip(samples, -1.0, 1.0) * 32767).astype("<i2")
        wav = io.BytesIO()
        with wave.open(wav, "wb") as w:
            w.setnchannels(1)
            w.setsampwidth(2)
            w.setframerate(model.sr)
            w.writeframes(pcm.tobytes())
        return wav.getvalue()

    model = None
    for line in sys.stdin.buffer:
        asked = json.loads(line)
        try:
            if asked["do"] == "doze":
                move(model, "cpu")
                answer()
                continue
            if model is None:
                imported = time.monotonic()
                model = ChatterboxTTS.from_pretrained(device="cuda")
                loaded = time.monotonic()
                if asked["do"] == "wake":
                    # The first line takes longer; this one nobody waits for.
                    generate(model, "Ready.")
                tidy()
                print(
                    f"Libraries {imported - started:.0f} s, model {loaded - imported:.0f} s, "
                    f"first line {time.monotonic() - loaded:.0f} s",
                    file=sys.stderr,
                    flush=True,
                )
            elif str(model.device) == "cpu":
                move(model, "cuda")
            answer(generate(model, asked["text"]) if asked["do"] == "say" else b"")
        except Exception as e:
            print(f"The model had trouble: {type(e).__name__}: {e}", file=sys.stderr, flush=True)
            out.write(struct.pack("<i", -1))
            out.flush()


def main():
    global voice
    voice = Voice()
    if voice.state == "first load":
        print("Loski's voice is loading for the first time (a 3 GB download)", flush=True)
        threading.Thread(target=first_load, daemon=True).start()
    threading.Thread(target=voice.look_after, daemon=True).start()
    print(f"Loski's voice is on port {PORT}", flush=True)
    ThreadingHTTPServer(("0.0.0.0", PORT), Handler).serve_forever()


def first_load():
    """Downloads the model and tries it, until that works."""
    while voice.state == "first load":
        try:
            voice.wake()
        except Exception as e:
            print(f"Loski's voice couldn't load: {e}; trying again in a minute", flush=True)
            time.sleep(60)


if __name__ == "__main__":
    worker() if sys.argv[1:] == ["worker"] else main()
