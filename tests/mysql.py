"""Starts a private MariaDB that only this computer can reach, runs a command, and stops it again.

    python3 tests/mysql.py COMMAND...

Until the command ends, target/test-mysql has server.url, for tests that create databases themselves,
and chattower.url, an empty database for the app. Nothing of an installed MariaDB is used or changed.
"""
import os, pathlib, secrets, shutil, socket, subprocess, sys, time

home = pathlib.Path(__file__).resolve().parent.parent / "target/test-mysql"
if home.exists(): shutil.rmtree(home)
home.mkdir(mode=0o700, parents=True)
with socket.socket() as s: s.bind(("127.0.0.1", 0)); port = s.getsockname()[1]
word = secrets.token_hex(16)
url = f"mysql://chattower:{word}@127.0.0.1:{port}/"
os.umask(0o077)
(home / "init.sql").write_text(f"CREATE USER chattower@127.0.0.1 IDENTIFIED BY '{word}';\nGRANT ALL ON *.* TO chattower@127.0.0.1;\nCREATE DATABASE app;\n")
log = open(home / "log", "w")
subprocess.run(["mariadb-install-db", "--no-defaults", f"--datadir={home}/data"], check=True, stdout=log, stderr=log)
server = subprocess.Popen(["mariadbd", "--no-defaults", f"--datadir={home}/data", f"--socket={home}/sock", f"--port={port}", "--bind-address=127.0.0.1", f"--pid-file={home}/pid", f"--init-file={home}/init.sql"], stdout=log, stderr=log)
try:
    for _ in range(300):
        if server.poll() is not None: sys.exit("MariaDB didn't start, see " + str(home / "log"))
        try: socket.create_connection(("127.0.0.1", port), 1).close(); break
        except OSError: time.sleep(.1)
    (home / "server.url").write_text(url)
    (home / "chattower.url").write_text(url + "app")
    code = subprocess.run(sys.argv[1:]).returncode
finally:
    server.terminate(); server.wait()
    shutil.rmtree(home)
sys.exit(code)
