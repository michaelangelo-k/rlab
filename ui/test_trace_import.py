"""Check the local Alibaba shard importer at its command-line boundary."""

import io
import subprocess
import sys
import tarfile
import tempfile
import unittest
from pathlib import Path

HEADER = "timestamp,traceid,service,rpc_id,rpctype,um,uminstanceid,interface,dm,dminstanceid,rt\n"
ROWS = """\
18,T_2,S_78126003,0.1,rpc,MS_8,p1,query,MS_9,p4,9.0
14,T_2,S_78126003,0.1,rpc,MS_8,p2,query,MS_9,p3,4.0
14,T_1,S_78126003,0.1,db,MS_3,p2,read,MS_5,p5,0.0
14,T_1,S_78126003,0.2,db,MS_3,p2,read,MS_5,p5,1.0
11,T_1,S_9,0.1,http,MS_1,p1,home,MS_2,p2,3.0
15,T_3,S_78126003,0.1,rpc,MS_8,p1,query,MS_9,p3,4.0
15,T_3,S_78126003,0.1,rpc,MS_8,p1,store,MS_9,p3,4.0
15,T_3,S_78126003,0.1,rpc,MS_8,p1,query,MS_9,p3,4.0
16,T_3,S_78126003,0.2,rpc,UNKNOWN,p1,query,MS_9,p3,4.0
16,T_3,S_78126003,0.3,rpc,MS_9,p1,query,MS_9,p3,4.0
16,T_3,S_78126003,0.4,0.4,rpc,MS_8,p1,query,MS_9,p3,4.0
17,T_3,S_78126003,0.5,rpc,MS_8,p1,query,MS_9,p3,NaN
"""


class TraceImportTest(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.source = Path(tmp.name) / "CallGraph_0.csv"
        self.output = Path(tmp.name) / "calls.csv"
        self.source.write_text(HEADER + ROWS)

    def invoke(self, source, *args):
        return subprocess.run(
            [
                sys.executable,
                Path(__file__).parent / "adapters/trace_import.py",
                source,
                self.output,
                *args,
            ],
            capture_output=True,
            text=True,
            check=False,
        )

    def test_paired_observations_conflicts_and_independent_calls(self):
        result = self.invoke(self.source)
        self.assertEqual(result.returncode, 0, result.stderr)
        # Same trace and rpc_id with different interfaces is ambiguous, even
        # when two of three agree. Separate rpc_ids on one edge survive.
        self.assertEqual(
            self.output.read_bytes(),
            b"tid,idx,u,d,mode,iface,t,ms,nobs\n"
            b"T_1,0.1,MS_3,MS_5,db,read,14,0,1\n"
            b"T_1,0.2,MS_3,MS_5,db,read,14,1,1\n"
            b"T_2,0.1,MS_8,MS_9,rpc,query,14,9,2\n",
        )
        self.assertIn("1 ambiguous", result.stdout)
        self.assertIn("3 observations in 1 ambiguous", result.stdout)
        self.assertIn("2 malformed", result.stdout)

    def test_archive_service_selection_and_overwrite_guard(self):
        path = self.source.with_suffix(".tar.gz")
        payload = self.source.read_bytes()
        with tarfile.open(path, "w:gz") as archive:
            member = tarfile.TarInfo(self.source.name)
            member.size = len(payload)
            archive.addfile(member, io.BytesIO(payload))
        result = self.invoke(path, "--service", "S_9")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("already exists", self.invoke(self.source).stderr)
        self.assertEqual(
            self.output.read_bytes(),
            b"tid,idx,u,d,mode,iface,t,ms,nobs\nT_1,0.1,MS_1,MS_2,http,home,11,3,1\n",
        )

    def test_incomplete_or_multiple_shards_do_not_publish_partial_results(self):
        path = self.source.with_suffix(".tar.gz")
        payload = self.source.read_bytes()
        with tarfile.open(path, "w:gz") as archive:
            for name in ("CallGraph_0.csv", "CallGraph_1.csv"):
                member = tarfile.TarInfo(name)
                member.size = len(payload)
                archive.addfile(member, io.BytesIO(payload))
        invalid = self.invoke(path)
        self.assertNotEqual(invalid.returncode, 0)
        self.assertIn("single CSV", invalid.stderr)
        self.assertFalse(self.output.exists())
        with tarfile.open(path, "w:gz") as archive:
            archive.add(self.source, arcname=self.source.name)
        path.write_bytes(path.read_bytes()[:-4])
        incomplete = self.invoke(path)
        self.assertNotEqual(incomplete.returncode, 0)
        self.assertIn("end-of-stream", incomplete.stderr)
        self.assertFalse(self.output.exists())

    def test_no_usable_calls_or_incorrect_schema_leaves_no_output(self):
        absent = self.invoke(self.source, "--service", "S_99")
        self.assertNotEqual(absent.returncode, 0)
        self.assertIn("S_99", absent.stderr)
        self.assertFalse(self.output.exists())
        self.source.write_text(HEADER.replace("um,", "dm,") + ROWS)
        invalid = self.invoke(self.source)
        self.assertNotEqual(invalid.returncode, 0)
        self.assertIn("header", invalid.stderr)
        self.assertFalse(self.output.exists())
