"""Regression tests for the standalone backup script (no cloud credentials)."""
import datetime
import fcntl
import hashlib
import io
import json
import os
from pathlib import Path
import sqlite3
import subprocess
import sys
import tarfile
import tempfile
import unittest

SCRIPT = Path(__file__).resolve().parents[1] / "taskix-backup.py"


class BackupTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name).resolve()
        self.database = self.root / "source.sqlite3"
        self.connection = sqlite3.connect(self.database)
        self.addCleanup(self.connection.close)
        self.connection.execute("PRAGMA journal_mode=WAL")
        self.connection.execute("CREATE TABLE evidence (value TEXT)")
        self.connection.execute("INSERT INTO evidence VALUES ('committed')")
        self.connection.commit()
        self.config = self.root / "taskix.toml"
        self.config.write_text(f'schema_version = 1\n[storage]\npath = {json.dumps(str(self.database))}\n')
        self.output = self.root / "backups"
        self.rclone = self.root / "rclone"
        self.rclone.write_text(f'''#!{sys.executable}
import os, pathlib, sys
root = pathlib.Path(os.environ["MOCK_ROOT"])
with (root / "calls").open("a") as output:
    output.write(__import__("json").dumps(sys.argv[1:]) + "\\n")
if os.environ.get("MOCK_FAIL") or pathlib.Path(sys.argv[2]).name == os.environ.get("MOCK_FAIL_ARCHIVE"):
    print(os.environ.get("MOCK_ERROR", "provider-secret"), file=sys.stderr)
    sys.exit(7)
(root / "uploaded.tar.gz").write_bytes(pathlib.Path(sys.argv[2]).read_bytes())
''')
        self.rclone.chmod(0o700)

    def run_backup(self, *args, fail=False, fail_archive="", default_output=False,
                   error="provider-secret", memory_enabled="false"):
        output_args = [] if default_output else ["--output-dir", str(self.output)]
        return subprocess.run(
            [sys.executable, str(SCRIPT), "--config", str(self.config),
             *output_args, "--remote", "r2:bucket/taskix/host",
             "--rclone", str(self.rclone), *args],
            env={**os.environ, "TASKIX_MEMORY_ENABLED": memory_enabled, "MOCK_ROOT": str(self.root),
                 "MOCK_FAIL": "1" if fail else "", "MOCK_FAIL_ARCHIVE": fail_archive, "MOCK_ERROR": error},
            capture_output=True, text=True, timeout=15,
        )

    def assert_success(self, result):
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def memory_fixture(self, custom=False, task_completion=None, memory_completion=None):
        memory = self.root / ("custom-memory.sqlite3" if custom else "memory.sqlite3")
        source = {"instance_id": "instance", "receipt_id": "receipt", "sequence": 1,
                  "project_id": "project", "session_id": "session", "turn_id": "turn",
                  "revision": 1, "job_id": None, "recorded_at": 1,
                  "messages": [{"id": "m", "role": "user", "text": "External decision"}]}
        self.connection.executescript("""
            CREATE TABLE memory_source_identity (singleton INTEGER PRIMARY KEY, instance_id TEXT);
            INSERT INTO memory_source_identity VALUES (1,'instance');
            CREATE TABLE memory_source_outbox (sequence INTEGER PRIMARY KEY, receipt_id TEXT,
                project_id TEXT, session_id TEXT, turn_id TEXT, revision INTEGER, snapshot TEXT);
        """)
        snapshot = {key: source[key] for key in ("job_id", "recorded_at", "messages")}
        snapshot["messages"] = [message.copy() for message in source["messages"]]
        if task_completion is not None:
            snapshot["messages"][0]["completed_at_ms"] = task_completion
        if memory_completion is not None:
            source["messages"][0]["completed_at_ms"] = memory_completion
        self.connection.execute("INSERT INTO memory_source_outbox VALUES (1,'receipt','project','session','turn',1,?)",
                                (json.dumps(snapshot),))
        self.connection.commit()
        with sqlite3.connect(memory) as db:
            db.executescript("""
                PRAGMA application_id=0x41584d4d;
                PRAGMA user_version=1;
                CREATE TABLE sources (receipt_id TEXT PRIMARY KEY, instance_id TEXT, data TEXT);
                CREATE TABLE memory_metadata (key TEXT PRIMARY KEY, value TEXT);
                INSERT INTO memory_metadata VALUES ('source_instance','instance');
            """)
            db.execute("INSERT INTO sources VALUES ('receipt','instance',?)", (json.dumps(source),))
        if custom:
            with self.config.open("a") as stream:
                stream.write(f'\n[memory.storage]\npath = {json.dumps(str(memory))}\n')
        return memory

    def restore(self, archive, destination):
        return subprocess.run([sys.executable, str(SCRIPT), "--restore", str(archive),
                               "--restore-dir", str(destination)], capture_output=True, text=True, timeout=15)

    def assert_task_only_fallback(self, result):
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("Local snapshot saved:", result.stdout)
        archive = sorted(self.output.glob("*.tar.gz"))[-1]
        with tarfile.open(archive) as package:
            self.assertEqual(set(package.getnames()), {"tasks.sqlite3", "manifest.json"})
            manifest = json.load(package.extractfile("manifest.json"))
            self.assertEqual(manifest["memory_status"], "unavailable")
        destination = self.root / archive.name.removesuffix(".tar.gz")
        self.assert_success(self.restore(archive, destination))
        with sqlite3.connect(destination / "tasks.sqlite3") as database:
            self.assertEqual(database.execute("SELECT value FROM evidence").fetchall(), [("committed",)])
        calls = [json.loads(line) for line in (self.root / "calls").read_text().splitlines()]
        self.assertIn(archive, [Path(call[1]) for call in calls])

    def test_dual_database_backup_restores_validated_pair_without_overwrite(self):
        self.memory_fixture(custom=True)
        self.assert_success(self.run_backup())
        archive = next(self.output.glob("*.tar.gz"))
        with tarfile.open(archive) as package:
            self.assertEqual(set(package.getnames()), {"tasks.sqlite3", "memory.sqlite3", "manifest.json"})
            manifest = json.load(package.extractfile("manifest.json"))
            self.assertEqual(manifest["format_version"], 2)
            self.assertEqual(manifest["coverage"]["source_instance"], "instance")
            self.assertEqual(manifest["coverage"]["memory_sources"], 1)
        destination = self.root / "recovered"
        self.assert_success(self.restore(archive, destination))
        with sqlite3.connect(destination / "memory.sqlite3") as db:
            self.assertEqual(db.execute("SELECT count(*) FROM sources").fetchone(), (1,))
        self.assertNotEqual(self.restore(archive, destination).returncode, 0)

    def test_existing_default_memory_is_backed_up_even_when_disabled(self):
        self.memory_fixture()
        self.assert_success(self.run_backup())
        with tarfile.open(next(self.output.glob("*.tar.gz"))) as package:
            self.assertIn("memory.sqlite3", package.getnames())

    def test_memory_message_completion_time_preserves_a_valid_pair(self):
        self.memory_fixture(task_completion=1025, memory_completion=1025)
        self.assert_success(self.run_backup())
        archive = next(self.output.glob("*.tar.gz"))
        self.assert_success(self.restore(archive, self.root / "recovered"))
        with tarfile.open(archive) as package:
            self.assertEqual(json.load(package.extractfile("manifest.json"))["coverage"]["memory_sources"], 1)

    def test_legacy_memory_source_can_omit_completion_time_from_task_message(self):
        self.memory_fixture(task_completion=1025)
        self.assert_success(self.run_backup())
        archive = next(self.output.glob("*.tar.gz"))
        self.assert_success(self.restore(archive, self.root / "recovered"))

    def test_different_memory_message_completion_time_rejects_pair(self):
        self.memory_fixture(task_completion=1025, memory_completion=1026)
        result = self.run_backup()
        self.assertIn("histories differ", result.stderr)
        self.assert_task_only_fallback(result)

    def test_timestamp_id_schema_backup_restores_without_changing_schema(self):
        memory = self.memory_fixture(custom=True)
        with sqlite3.connect(memory) as db:
            db.execute("PRAGMA user_version=2")
        self.assert_success(self.run_backup())
        archive = next(self.output.glob("*.tar.gz"))
        with tarfile.open(archive) as package:
            manifest = json.load(package.extractfile("manifest.json"))
            self.assertEqual(manifest["memory"]["sqlite_user_version"], 2)
            self.assertEqual(manifest["coverage"]["memory_sources"], 1)
        destination = self.root / "recovered"
        self.assert_success(self.restore(archive, destination))
        with sqlite3.connect(destination / "memory.sqlite3") as db:
            self.assertEqual(db.execute("PRAGMA user_version").fetchone(), (2,))
            with sqlite3.connect(memory) as original:
                self.assertEqual(db.execute("SELECT * FROM sources").fetchall(),
                                 original.execute("SELECT * FROM sources").fetchall())

    def test_atomic_fact_schema_backup_restores_without_changing_schema(self):
        memory = self.memory_fixture(custom=True)
        with sqlite3.connect(memory) as db:
            db.execute("PRAGMA user_version=3")
        self.assert_success(self.run_backup())
        archive = next(self.output.glob("*.tar.gz"))
        with tarfile.open(archive) as package:
            manifest = json.load(package.extractfile("manifest.json"))
            self.assertEqual(manifest["memory"]["sqlite_user_version"], 3)
            self.assertEqual(manifest["coverage"]["memory_sources"], 1)
        destination = self.root / "recovered"
        self.assert_success(self.restore(archive, destination))
        with sqlite3.connect(destination / "memory.sqlite3") as db:
            self.assertEqual(db.execute("PRAGMA user_version").fetchone(), (3,))
            with sqlite3.connect(memory) as original:
                self.assertEqual(db.execute("SELECT * FROM sources").fetchall(),
                                 original.execute("SELECT * FROM sources").fetchall())

    def test_cancelled_source_schema_backup_restores_without_changing_schema(self):
        memory = self.memory_fixture(custom=True)
        with sqlite3.connect(memory) as db:
            db.execute("PRAGMA user_version=4")
        self.assert_success(self.run_backup())
        archive = next(self.output.glob("*.tar.gz"))
        with tarfile.open(archive) as package:
            manifest = json.load(package.extractfile("manifest.json"))
            self.assertEqual(manifest["memory"]["sqlite_user_version"], 4)
            self.assertEqual(manifest["coverage"]["memory_sources"], 1)
        destination = self.root / "recovered"
        self.assert_success(self.restore(archive, destination))
        with sqlite3.connect(destination / "memory.sqlite3") as db:
            self.assertEqual(db.execute("PRAGMA user_version").fetchone(), (4,))
            with sqlite3.connect(memory) as original:
                self.assertEqual(db.execute("SELECT * FROM sources").fetchall(),
                                 original.execute("SELECT * FROM sources").fetchall())

    def test_unsupported_memory_schema_or_identity_keeps_task_snapshot(self):
        memory = self.memory_fixture()
        for version, identity in ((0, 0x41584d4d), (5, 0x41584d4d), (2, 0)):
            with self.subTest(version=version, identity=identity):
                with sqlite3.connect(memory) as db:
                    db.execute(f"PRAGMA user_version={version}")
                    db.execute(f"PRAGMA application_id={identity}")
                result = self.run_backup()
                self.assertIn("unsupported memory database identity or schema", result.stderr)
                self.assert_task_only_fallback(result)

    def test_non_object_memory_receipt_keeps_task_snapshot_and_uploads_it(self):
        memory = self.memory_fixture()
        for data in ("[]", "null", '"unexpected"'):
            with self.subTest(data=data):
                with sqlite3.connect(memory) as db:
                    db.execute("UPDATE sources SET data=? WHERE receipt_id='receipt'", (data,))
                result = self.run_backup()
                self.assert_task_only_fallback(result)
                self.assertIn("Memory omitted from task snapshot: invalid Memory source receipt", result.stderr)
                self.assertNotIn("Traceback", result.stderr)

    def test_mismatched_source_history_keeps_task_snapshot(self):
        self.memory_fixture()
        self.connection.execute("UPDATE memory_source_outbox SET snapshot='{}'")
        self.connection.commit()
        result = self.run_backup()
        self.assertIn("histories differ", result.stderr)
        self.assert_task_only_fallback(result)

    def test_restore_legacy_archive_and_reject_checksum_corruption(self):
        self.assert_success(self.run_backup())
        archive = next(self.output.glob("*.tar.gz"))
        self.assert_success(self.restore(archive, self.root / "legacy"))
        with tarfile.open(archive) as package:
            manifest = package.extractfile("manifest.json").read()
        with tarfile.open(archive, "w:gz") as package:
            for name, data in (("manifest.json", manifest), ("tasks.sqlite3", b"corrupt")):
                member = tarfile.TarInfo(name)
                member.size = len(data)
                package.addfile(member, io.BytesIO(data))
        result = self.restore(archive, self.root / "corrupt")
        self.assertNotEqual(result.returncode, 0)
        self.assertFalse((self.root / "corrupt").exists())

    def test_dual_upgrade_retries_legacy_archives_in_same_directory(self):
        self.assert_success(self.run_backup())
        self.memory_fixture()
        self.assert_success(self.run_backup())
        self.assertEqual(len(list(self.output.glob("*.tar.gz"))), 2)

    def test_missing_configured_memory_keeps_task_snapshot_and_reports_failure(self):
        for value in ("true", "1"):
            result = self.run_backup(memory_enabled=value)
            self.assertIn("memory database is missing", result.stderr)
            self.assert_task_only_fallback(result)

    def test_corrupt_memory_database_keeps_task_snapshot(self):
        (self.root / "memory.sqlite3").write_bytes(b"invalid SQLite data")
        result = self.run_backup()
        self.assertIn("Memory snapshot failed", result.stderr)
        self.assert_task_only_fallback(result)

    def test_restore_rejects_symlink_members_without_creating_destination(self):
        archive = self.root / "taskix-2026-09-29.tar.gz"
        with tarfile.open(archive, "w:gz") as package:
            member = tarfile.TarInfo("tasks.sqlite3")
            member.type = tarfile.SYMTYPE
            member.linkname = "/tmp/foreign"
            package.addfile(member)
        result = self.restore(archive, self.root / "unsafe")
        self.assertNotEqual(result.returncode, 0)
        self.assertFalse((self.root / "unsafe").exists())

    def test_omitted_output_creates_backups_next_to_database(self):
        self.assertFalse(self.output.exists())
        self.assert_success(self.run_backup(default_output=True))
        archives = list((self.database.parent / "backups").glob("*.tar.gz"))
        self.assertEqual(len(archives), 1)
        calls = [json.loads(line) for line in (self.root / "calls").read_text().splitlines()]
        self.assertEqual(Path(calls[0][1]).resolve(), archives[0].resolve())

    def test_explicit_output_overrides_database_default(self):
        custom = self.root / "custom" / "archives"
        self.assert_success(self.run_backup("--output-dir", str(custom)))
        self.assertEqual(len(list(custom.glob("*.tar.gz"))), 1)
        self.assertFalse((self.database.parent / "backups").exists())

    def test_archive_root_retains_snapshots_across_database_path_changes(self):
        stable = self.root / "snapshots"
        self.assert_success(self.run_backup("--archive-root", str(stable), default_output=True))
        previous = next(stable.glob("*/*.tar.gz"))
        saved = previous.read_bytes()
        replacement = self.root / "new-store" / "tasks.sqlite3"
        replacement.parent.mkdir()
        with sqlite3.connect(replacement) as database:
            self.connection.backup(database)
        self.config.write_text(f'schema_version = 1\n[storage]\npath = {json.dumps(str(replacement))}\n')
        self.assert_success(self.run_backup("--archive-root", str(stable), default_output=True))
        newest = next(path for path in stable.glob("*/*.tar.gz") if path != previous)
        self.assertNotEqual(previous.parent, newest.parent)
        self.assertEqual(previous.read_bytes(), saved)
        self.assert_success(self.restore(previous, self.root / "old-store-recovered"))
        self.assert_success(self.restore(newest, self.root / "new-store-recovered"))

    def test_wal_snapshot_can_be_restored_and_each_run_creates_a_new_archive(self):
        self.connection.execute("INSERT INTO evidence VALUES ('uncommitted')")
        self.assert_success(self.run_backup())
        archives = list(self.output.glob("*.tar.gz"))
        self.assertEqual(len(archives), 1)
        archive = archives[0]
        self.assertRegex(archive.name, r"^taskix-\d{4}-\d{2}-\d{2}-\d{6}-\d{6}\.tar\.gz$")
        original = archive.read_bytes()
        with tarfile.open(archive) as package:
            self.assertEqual(set(package.getnames()), {"tasks.sqlite3", "manifest.json"})
            database = package.extractfile("tasks.sqlite3").read()
            manifest = json.load(package.extractfile("manifest.json"))
        self.assertEqual(manifest["sha256"], hashlib.sha256(database).hexdigest())
        restored = self.root / "restored.sqlite3"
        restored.write_bytes(database)
        with sqlite3.connect(restored) as connection:
            self.assertEqual(connection.execute("SELECT value FROM evidence").fetchall(), [("committed",)])
            self.assertEqual(connection.execute("PRAGMA integrity_check").fetchone(), ("ok",))
        self.connection.rollback()
        self.connection.execute("INSERT INTO evidence VALUES ('later')")
        self.connection.commit()
        self.assert_success(self.run_backup())
        self.assertEqual(original, archive.read_bytes())
        archives = sorted(self.output.glob("*.tar.gz"))
        self.assertEqual(len(archives), 2)
        with tarfile.open(archives[-1]) as package:
            restored.write_bytes(package.extractfile("tasks.sqlite3").read())
        with sqlite3.connect(restored) as connection:
            self.assertEqual(connection.execute("SELECT value FROM evidence").fetchall(),
                             [("committed",), ("later",)])
        calls = [json.loads(line) for line in (self.root / "calls").read_text().splitlines()]
        self.assertEqual(len(calls), 3)
        self.assertEqual(calls[0][0], "copyto")
        self.assertIn("--immutable", calls[0])
        self.assertIn("--s3-no-check-bucket", calls[0])
        self.assertEqual(calls[0][2], f"r2:bucket/taskix/host/{archive.name}")
        self.assertEqual(archive.stat().st_mode & 0o777, 0o600)

    def test_upload_failure_preserves_archive_for_retry_without_leaking_stderr(self):
        result = self.run_backup(fail=True)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("rclone upload failed", result.stderr)
        self.assertNotIn("provider-secret", result.stdout + result.stderr)
        archive = next(self.output.glob("*.tar.gz"))
        original = archive.read_bytes()
        self.assert_success(self.run_backup())
        self.assertEqual(original, archive.read_bytes())

    def test_local_only_snapshot_is_uploaded_by_next_normal_run(self):
        self.assert_success(self.run_backup("--local-only"))
        previous = next(self.output.glob("*.tar.gz"))
        self.assertFalse((self.root / "calls").exists())
        self.assert_success(self.restore(previous, self.root / "local"))
        self.assert_success(self.run_backup())
        newest = sorted(self.output.glob("*.tar.gz"))[-1]
        calls = [json.loads(line) for line in (self.root / "calls").read_text().splitlines()]
        self.assertEqual([Path(call[1]) for call in calls], [newest, previous])

    def test_rejected_old_upload_cannot_block_new_snapshot_upload(self):
        self.assert_success(self.run_backup())
        previous = next(self.output.glob("*.tar.gz"))
        original = previous.read_bytes()
        (self.root / "calls").unlink()
        result = self.run_backup(fail_archive=previous.name)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("rclone upload failed", result.stderr)
        newest = sorted(self.output.glob("*.tar.gz"))[-1]
        calls = [json.loads(line) for line in (self.root / "calls").read_text().splitlines()]
        self.assertEqual([Path(call[1]) for call in calls], [newest, previous])
        self.assertEqual((self.root / "uploaded.tar.gz").read_bytes(), newest.read_bytes())
        self.assertEqual(previous.read_bytes(), original)

    def test_access_denied_reports_actionable_reason_without_provider_secrets(self):
        result = self.run_backup(fail=True, error=(
            "operation error S3: ListObjectsV2, https response error StatusCode: 403, "
            "api error AccessDenied: Access Denied; token=provider-secret"))
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("AccessDenied", result.stderr)
        self.assertIn("HTTP 403", result.stderr)
        self.assertIn("bucket", result.stderr)
        self.assertNotIn("provider-secret", result.stdout + result.stderr)

    def test_unknown_provider_error_has_manual_diagnostic_guidance(self):
        result = self.run_backup(fail=True)
        self.assertIn("rclone copyto", result.stderr)
        self.assertNotIn("provider-secret", result.stdout + result.stderr)

    def test_missing_database_is_not_created(self):
        self.connection.close()
        self.database.unlink()
        result = self.run_backup()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("source database", result.stderr)
        self.assertFalse(self.database.exists())
        self.assertFalse((self.root / "calls").exists())

    def test_process_lock_prevents_overlapping_backup(self):
        self.output.mkdir()
        with (self.output / ".backup.lock").open("w") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
            result = self.run_backup()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("already running", result.stderr)
        self.assertFalse((self.root / "calls").exists())

    def test_corrupt_existing_archive_is_not_uploaded_or_overwritten(self):
        self.output.mkdir()
        archive = self.output / f"taskix-{datetime.date.today().isoformat()}.tar.gz"
        archive.write_bytes(b"broken")
        self.assertNotEqual(self.run_backup().returncode, 0)
        self.assertEqual(archive.read_bytes(), b"broken")
        newest = next(path for path in self.output.glob("*.tar.gz") if path != archive)
        calls = [json.loads(line) for line in (self.root / "calls").read_text().splitlines()]
        self.assertEqual([Path(call[1]) for call in calls], [newest])

    def test_database_and_remote_identity_cannot_share_an_output_directory(self):
        self.assert_success(self.run_backup())
        result = self.run_backup("--remote", "s3:other-bucket/backups")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("different database or remote", result.stderr)

    def test_inline_credentials_and_local_destination_are_rejected(self):
        for remote in [":s3,key=secret:bucket", "/tmp/backups", "https://user:secret@host/path"]:
            with self.subTest(remote=remote):
                result = self.run_backup("--remote", remote)
                self.assertNotEqual(result.returncode, 0)
                self.assertNotIn("secret", result.stdout + result.stderr)
                self.assertFalse((self.root / "calls").exists())

    def test_older_failed_archives_are_retried_with_today(self):
        self.assert_success(self.run_backup())
        today = next(self.output.glob("*.tar.gz"))
        yesterday = (datetime.date.today() - datetime.timedelta(days=1)).isoformat()
        with tarfile.open(today) as package:
            database = package.extractfile("tasks.sqlite3").read()
            manifest = json.load(package.extractfile("manifest.json"))
        manifest["backup_date"] = yesterday
        manifest.pop("backup_timestamp", None)
        previous = self.output / f"taskix-{yesterday}.tar.gz"
        with tarfile.open(previous, "w:gz") as package:
            for name, content in [("tasks.sqlite3", database),
                                  ("manifest.json", json.dumps(manifest).encode())]:
                entry = tarfile.TarInfo(name)
                entry.size = len(content)
                package.addfile(entry, io.BytesIO(content))
        (self.root / "calls").unlink()
        self.assert_success(self.run_backup())
        calls = [json.loads(line) for line in (self.root / "calls").read_text().splitlines()]
        self.assertEqual(len(calls), 3)
        newest = max(path for path in self.output.glob("*.tar.gz") if path not in (previous, today))
        self.assertEqual([Path(call[1]) for call in calls], [newest, previous, today])

    def test_truncated_archive_reports_a_clean_error_and_uploads_new_snapshot(self):
        self.assert_success(self.run_backup())
        archive = next(self.output.glob("*.tar.gz"))
        archive.write_bytes(archive.read_bytes()[:20])
        (self.root / "calls").unlink()
        result = self.run_backup()
        self.assertNotEqual(result.returncode, 0)
        self.assertNotIn("Traceback", result.stderr)
        newest = sorted(self.output.glob("*.tar.gz"))[-1]
        calls = [json.loads(line) for line in (self.root / "calls").read_text().splitlines()]
        self.assertEqual([Path(call[1]) for call in calls], [newest])


if __name__ == "__main__":
    unittest.main()
