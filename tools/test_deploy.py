"""deploy/deploy.sh against stand-ins for docker, nginx and curl: what it starts, stops and records."""
from __future__ import annotations

import os
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

SCRIPT = Path(__file__).resolve().parent.parent / "deploy" / "deploy.sh"
# Each stand-in logs its call. A port listed in `down` is not ready, `pull` or `nginx` there fails that step.
DOCKER = """#!/bin/bash
echo "${IMAGE:-} $*" >>"$FAKE/calls"
[[ "$1 $2" != "image inspect" ]] && ! { [[ $1 == pull ]] && grep -qx pull "$FAKE/down"; }
"""
CURL = """#!/bin/bash
port=${*: -1}; port=${port#*127.0.0.1:}; ! grep -qx "${port%%/*}" "$FAKE/down"
"""
NGINX = """#!/bin/bash
echo "nginx $*" >>"$FAKE/calls"; ! grep -qx nginx "$FAKE/down"
"""


class Deploy(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        self.upstream = self.root / "nginx" / "upstream.conf"
        (self.root / "bin").mkdir()
        for name, text in (("docker", DOCKER), ("curl", CURL), ("nginx", NGINX), ("sleep", "#!/bin/bash\n")):
            (self.root / "bin" / name).write_text(text)
            (self.root / "bin" / name).chmod(0o755)
        shutil.copy(SCRIPT, self.root)
        (self.root / "mulearn.env").touch()

    def run_it(self, *args, down=()):
        """Exit code and calls of one run, with the parts named in `down` failing."""
        (self.root / "down").write_text("".join(f"{d}\n" for d in down))
        (self.root / "calls").write_text("")
        env = {**os.environ, "PATH": f"{self.root}/bin:{os.environ['PATH']}", "FAKE": str(self.root),
               "UPSTREAM": str(self.upstream), "READY_SECS": "1"}
        done = subprocess.run(["bash", self.root / "deploy.sh", *args], env=env, capture_output=True, text=True)
        self.output = done.stdout + done.stderr
        return done.returncode, (self.root / "calls").read_text().splitlines()

    def state(self):
        read = lambda n: (self.root / "state" / n).read_text().strip()  # noqa: E731
        return [read(n) if (self.root / "state" / n).exists() else None for n in ("slot", "image", "previous", "worker")]

    def test_deploys_alternate_slots_and_roll_back(self):
        code, calls = self.run_it("app:1")
        self.assertEqual(code, 0, self.output)
        up = "app:1 compose up -d --no-deps --force-recreate"
        self.assertEqual([c for c in calls if "up" in c.split() or "nginx" in c],
                         [f"{up} api-blue", f"{up} worker", "nginx -t", "nginx -s reload"])
        self.assertFalse([c for c in calls if "stop" in c], "nothing served before")
        self.assertIn("127.0.0.1:8201;", self.upstream.read_text())
        self.assertEqual(self.state(), ["blue", "app:1", "", "on"])

        code, calls = self.run_it("app:2")
        self.assertEqual(code, 0, self.output)
        self.assertEqual(calls[-1], "app:2 compose stop api-blue", "the old slot stops last")
        self.assertIn("127.0.0.1:8202;", self.upstream.read_text())
        self.assertEqual(self.state(), ["green", "app:2", "app:1", "on"])

        self.assertEqual(self.run_it("app:2")[0], 0, self.output)
        self.assertEqual(self.state(), ["blue", "app:2", "app:1", "on"], "the same image keeps the one to go back to")

        code, calls = self.run_it("--rollback")
        self.assertEqual(code, 0, self.output)
        self.assertIn(f"{up} worker", calls)
        self.assertEqual(self.state(), ["green", "app:1", "app:2", "on"])
        self.assertIn("image: app:1", (self.run_it("--status"), self.output)[1])

    def test_api_only_leaves_the_worker_alone(self):
        code, calls = self.run_it("--api-only", "app:1")
        self.assertEqual(code, 0, self.output)
        self.assertFalse([c for c in calls if "worker" in c])
        self.assertEqual(self.state(), ["blue", "app:1", "", None])
        self.assertEqual(self.run_it("--api-only", "app:2")[0], 0, self.output)
        code, calls = self.run_it("--rollback")
        self.assertEqual(code, 0, self.output)
        self.assertFalse([c for c in calls if "worker" in c], "a roll back starts no worker that was not on")

    def test_a_failed_step_keeps_the_old_version(self):
        self.assertEqual(self.run_it("app:1")[0], 0, self.output)
        before, served = self.state(), self.upstream.read_text()
        old_worker = "app:1 compose up -d --no-deps worker"
        for down, worker_back in (("pull", False), ("8202", False), ("9201", True), ("nginx", True)):
            with self.subTest(down=down):
                code, calls = self.run_it("app:2", down=[down])
                self.assertEqual(code, 1, self.output)
                self.assertIn("FAILED", self.output)
                self.assertEqual((self.state(), self.upstream.read_text()), (before, served))
                self.assertEqual(old_worker in calls, worker_back, calls)
                self.assertNotIn("app:2 compose stop api-blue", calls)
                if down != "pull":
                    self.assertIn("app:2 compose stop api-green", calls)

    def test_a_failed_first_worker_is_stopped(self):
        self.assertEqual(self.run_it("app:1", down=["9201"])[0], 1)
        self.assertIn("app:1 compose stop worker", (self.root / "calls").read_text())
        self.assertFalse(self.upstream.exists())

    def test_refuses_bad_use(self):
        for args in ((), ("--nope",), ("--api-only",), ("--rollback",)):
            with self.subTest(args=args):
                code, calls = self.run_it(*args)
                self.assertEqual((code, calls), (1, []), self.output)
        (self.root / "mulearn.env").unlink()
        self.assertEqual(self.run_it("app:1"), (1, []))

    def test_refuses_a_second_deploy_at_once(self):
        (self.root / "state").mkdir()
        with open(self.root / "state" / "lock", "w") as lock:
            subprocess.run(["flock", "-n", str(lock.fileno())], pass_fds=[lock.fileno()], check=True)
            self.assertEqual(self.run_it("app:1"), (1, []))
        self.assertIn("another deploy", self.output)


if __name__ == "__main__":
    unittest.main()
