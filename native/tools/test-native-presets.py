#!/usr/bin/env python3
"""Build and exercise native presets using isolated loopback databases."""
import json
import os
from pathlib import Path
import secrets
import shutil
import socket
import subprocess
import tempfile
import time
from contextlib import ExitStack

ROOT = Path(__file__).resolve().parents[1]


def port():
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        return sock.getsockname()[1]


def run(*args, **kwargs):
    subprocess.run(args, cwd=ROOT, check=True, **kwargs)


def stop(proc):
    if proc.poll() is None:
        proc.terminate()
        proc.wait(timeout=30)


def start(stack, *args):
    proc = subprocess.Popen(args, cwd=ROOT)
    stack.callback(stop, proc)
    return proc


def build():
    output = subprocess.check_output([
        "cargo", "test", "--offline", "-p", "rexa-drivers", "--test", "live",
        "--test", "compatibility", "--no-run", "--message-format=json"
    ], cwd=ROOT, text=True)
    binaries = {}
    for line in output.splitlines():
        item = json.loads(line)
        if item.get("executable"):
            binaries[item["target"]["name"]] = item["executable"]
    return binaries


def main():
    binaries = build()
    run(binaries["compatibility"], "coordinator_protocols", "--exact")
    root = os.environ.get("REXA_TEST_TMPDIR", "/tmp")
    if shutil.disk_usage(root).free < 1024**3:
        raise RuntimeError("Set REXA_TEST_TMPDIR to a volume with at least 1 GiB free")
    with tempfile.TemporaryDirectory(dir=root) as folder, ExitStack() as stack:
        path = Path(folder)
        os.environ["TMPDIR"] = folder
        pg, my = path / "pg", path / "my"
        pw = secrets.token_hex(16)
        secret = path / "pw"
        secret.write_text(pw + "\n")
        run("initdb", "-D", pg, "-U", "tester", "--pwfile", secret, "--auth=scram-sha-256",
            "--no-sync", "--locale=C", "-E", "UTF8", stdout=subprocess.DEVNULL)
        pg_port = port()
        run("pg_ctl", "-D", pg, "-l", path / "pg.log", "-o",
            f"-h 127.0.0.1 -k {path} -p {pg_port}", "-w", "start")
        stack.callback(run, "pg_ctl", "-D", pg, "-m", "fast", "-w", "stop")
        pg_url = f"postgres://tester:{pw}@127.0.0.1:{pg_port}/postgres?sslmode=disable"

        my_port = port()
        sock = path / "my.sock"
        run("mariadb-install-db", "--no-defaults", f"--datadir={my}", "--skip-test-db",
            "--auth-root-authentication-method=socket", stdout=subprocess.DEVNULL, timeout=120)
        server = start(stack, "mariadbd", "--no-defaults", f"--datadir={my}", f"--socket={sock}",
                       "--bind-address=127.0.0.1", f"--port={my_port}", "--innodb-buffer-pool-size=32M",
                       f"--pid-file={path}/my.pid", f"--log-error={path}/my.log")
        for _ in range(300):
            if server.poll() is not None:
                raise RuntimeError((path / "my.log").read_text())
            if sock.exists():
                break
            time.sleep(.1)
        run("mariadb", "--no-defaults", f"--socket={sock}", input=(
            "CREATE DATABASE rexa_test;"
            f"CREATE USER 'tester'@'127.0.0.1' IDENTIFIED BY '{pw}';"
            "GRANT ALL ON rexa_test.* TO 'tester'@'127.0.0.1';"
        ), text=True)
        my_url = f"mysql://tester:{pw}@127.0.0.1:{my_port}/rexa_test"
        env = dict(os.environ, REXA_TEMP_PG=pg_url, REXA_TEMP_MYSQL=my_url,
                   REXA_TEST_PG=pg_url, REXA_TEST_MYSQL=my_url)
        run(binaries["compatibility"], "--ignored", "--nocapture", env=env, timeout=120)
        run(binaries["live"], "--skip", "jdbc_bridge", "--test-threads=1", "--nocapture", env=env, timeout=180)


if __name__ == "__main__":
    main()
