import argparse
import io
import json
import logging
import pathlib
import sys
import threading
import wave
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

HOST = "127.0.0.1"
MAX_BODY = 64 * 1024
MAX_DRAIN = 1024 * 1024
MAX_TEXT_CHARS = 5000
LANGS = ("kk", "ru", "en")
VOICES = {
    "issai": ("kk", "kk_KZ-issai-high.onnx", 0),
    "issai-m1": ("kk", "kk_KZ-issai-high.onnx", 1),
    "dmitri": ("ru", "ru_RU-dmitri-medium.onnx", None),
    "joe": ("en", "en_US-joe-medium.onnx", None),
}
DEFAULTS = {"kk": "issai", "ru": "dmitri", "en": "joe"}
log = logging.getLogger("speech")


class ApiError(Exception):
    def __init__(self, status, message):
        super().__init__(message)
        self.status, self.message = status, message


class Piper:
    def __init__(self, folder):
        from piper import PiperVoice, SynthesisConfig

        self._config = SynthesisConfig
        self._lock = threading.Lock()
        models = {}
        for _, file, _ in VOICES.values():
            if file not in models:
                path = folder / file
                models[file] = PiperVoice.load(path, config_path=str(path) + ".json")
        self._models = models

    def synthesize(self, text, voice):
        _, file, speaker = VOICES[voice]
        buffer = io.BytesIO()
        with self._lock:
            with wave.open(buffer, "wb") as out:
                self._models[file].synthesize_wav(
                    text, out, syn_config=self._config(speaker_id=speaker)
                )
        return buffer.getvalue()


def choose_voice(request):
    voice = request.get("voice")
    lang = request.get("language")
    if lang is not None and lang not in LANGS:
        raise ApiError(400, "'language' must be one of kk, ru, en")
    if voice is not None and not isinstance(voice, str):
        raise ApiError(400, "'voice' must be a string")
    if voice in VOICES:
        return voice
    if voice in LANGS:
        return DEFAULTS[lang or voice]
    if voice:
        raise ApiError(400, "unknown voice %r; known: %s" % (voice, ", ".join(sorted(VOICES))))
    if lang is None:
        raise ApiError(400, "'language' (kk|ru|en) or 'voice' is required")
    return DEFAULTS[lang]


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    server_version = "speech"
    sys_version = ""
    timeout = 30
    engine = None

    def log_message(self, fmt, *args):
        log.info("%s %s", self.address_string(), fmt % args)

    def _send(self, status, body, kind):
        self.send_response(status)
        self.send_header("Content-Type", kind)
        self.send_header("Content-Length", str(len(body)))
        self.send_header("Cache-Control", "no-store")
        if self.close_connection:
            self.send_header("Connection", "close")
        self.end_headers()
        if self.command != "HEAD":
            self.wfile.write(body)

    def _json(self, status, value):
        body = json.dumps(value, ensure_ascii=False).encode("utf-8")
        self._send(status, body, "application/json; charset=utf-8")

    def _error(self, status, message):
        self.close_connection = True
        self._json(status, {"error": {"message": message}})

    def send_error(self, code, message=None, explain=None):
        self._error(code, message or "request refused")

    def _guard(self):
        if self.headers.get("Origin") is not None:
            raise ApiError(403, "requests with an Origin header are rejected")
        host = (self.headers.get("Host") or "").rsplit(":", 1)[0].strip("[]").lower()
        if host not in (HOST, "localhost", "::1"):
            raise ApiError(403, "unexpected Host header")

    def do_GET(self):
        try:
            self._guard()
            if self.path.split("?")[0] != "/health":
                raise ApiError(404, "not found")
            self._json(200, {"status": "ok", "voices": sorted(VOICES)})
        except ApiError as e:
            self._error(e.status, e.message)

    def _body(self):
        if self.headers.get("Transfer-Encoding"):
            raise ApiError(411, "Content-Length required")
        try:
            length = int(self.headers.get("Content-Length", ""))
        except ValueError:
            raise ApiError(411, "Content-Length required")
        if length < 0 or length > MAX_BODY:
            left = min(max(length, 0), MAX_DRAIN)
            while left > 0:
                chunk = self.rfile.read(min(left, 65536))
                if not chunk:
                    break
                left -= len(chunk)
            raise ApiError(413, "body larger than %d bytes" % MAX_BODY)
        return self.rfile.read(length)

    def do_POST(self):
        try:
            self._guard()
            if self.path.split("?")[0] != "/v1/audio/speech":
                raise ApiError(404, "not found")
            kind = (self.headers.get("Content-Type") or "").split(";")[0].strip().lower()
            if kind != "application/json":
                raise ApiError(415, "Content-Type must be application/json")
            try:
                request = json.loads(self._body().decode("utf-8"))
            except (UnicodeDecodeError, ValueError, RecursionError):
                raise ApiError(400, "body must be UTF-8 JSON")
            if not isinstance(request, dict):
                raise ApiError(400, "body must be a JSON object")
            text = request.get("input")
            if not isinstance(text, str) or not text.strip():
                raise ApiError(400, "'input' must be a non-empty string")
            if len(text) > MAX_TEXT_CHARS:
                raise ApiError(413, "'input' longer than %d characters" % MAX_TEXT_CHARS)
            if request.get("response_format", "wav") != "wav":
                raise ApiError(400, "only response_format 'wav' is supported")
            voice = choose_voice(request)
            self._send(200, self.engine.synthesize(text, voice), "audio/wav")
        except ApiError as e:
            self._error(e.status, e.message)
        except Exception:
            log.exception("synthesis failed")
            self._error(500, "synthesis failed")


class Server(ThreadingHTTPServer):
    daemon_threads = True

    def handle_error(self, request, client_address):
        if not isinstance(sys.exc_info()[1], ConnectionError):
            super().handle_error(request, client_address)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--port", type=int, default=8090)
    parser.add_argument("--voices", required=True)
    args = parser.parse_args()
    logging.basicConfig(level=logging.INFO, format="%(asctime)s %(levelname)s %(message)s")
    Handler.engine = Piper(pathlib.Path(args.voices))
    server = Server((HOST, args.port), Handler)
    log.info("listening on %s:%d", *server.server_address[:2])
    try:
        server.serve_forever()
    except KeyboardInterrupt:
        pass


if __name__ == "__main__":
    main()
