"""Exercise the Windows guest dependency against a disposable directory.

The WMI association and drive root are test doubles. No mounted VM is used.
"""
from base64 import b64encode
from pathlib import Path
import os
import subprocess
import tempfile
import unittest

SCRIPT=Path("crates/control/src/desktop_node/service/project_files.ps1")


@unittest.skipUnless(os.name == "nt", "Windows guest helper")
class Guest(unittest.TestCase):
    def test_verified_folder_lifecycle(self):
        source=SCRIPT.read_text(encoding="utf-8")
        self.assertEqual(source.count("$root = $drive + '\\'"),1)
        body=source.replace("$root = $drive + '\\'","$root = $env:GH_TEST_ROOT")
        mock="""
function Get-WmiObject {
    $d = New-Object PSObject -Property @{Signature=2345678901}
    $d | Add-Member ScriptMethod GetRelated {
        $p=New-Object PSObject -Property @{StartingOffset=1048576}
        $p | Add-Member ScriptMethod GetRelated {
            New-Object PSObject -Property @{DeviceID='K:';VolumeName='GH-Projects';FileSystem='NTFS';Size=2048;FreeSpace=1024}
        }
        return $p
    }
    return $d
}
"""
        with tempfile.TemporaryDirectory() as dest:
            def op(action, folder="", name="",stamp="",scratch="",code=0,signature="2345678901"):
                data=b"".join(b64encode(s.encode())+b"\r\n" for s in (signature,action,folder,name,stamp,scratch))
                p=subprocess.run(["powershell.exe","-NoLogo","-NoProfile","-NonInteractive","-Command",mock+body],
                                 input=data,capture_output=True,timeout=15,env=dict(os.environ,GH_TEST_ROOT=dest+os.sep))
                self.assertEqual(p.returncode,code,(action,p.stderr[:240]))
                return p.stdout.decode("ascii").strip().splitlines()
            self.assertEqual(op("list"),["GH1|K:|2048|1024","end"])
            op("list",signature="2",code=10)
            folder="子目录"
            leaf="中文 % $ (1) &.zip"
            new="release-1.0.zip"
            stage=".gh-"+"1"*32+".tmp"
            self.assertEqual(op("mkdir","",folder),["ok"])
            self.assertEqual(op("prepare",folder,leaf,"",stage),["K:"])
            (Path(dest)/stage).write_bytes(b"abc")
            self.assertEqual(op("finish",folder,leaf,"",stage),["ok"])
            seen=op("list",folder)
            self.assertEqual(seen[1].split("|")[2],b64encode(leaf.encode()).decode())
            stamp=seen[1].split("|")[1]
            self.assertEqual(op("read",folder,leaf,stamp),["K:"])
            op("delete",folder,leaf,"1-2-3",code=12)
            op("prepare",folder,leaf,"",stage,code=13)
            op("delete","",folder,op("list")[1].split("|")[1],code=14)
            self.assertEqual(op("rename",folder,leaf,stamp,new),["ok"])
            self.assertEqual((Path(dest)/folder/new).read_bytes(),b"abc")
            self.assertEqual(op("delete",folder,new,op("list",folder)[1].split("|")[1]),["ok"])
            self.assertEqual(op("delete","",folder,op("list")[1].split("|")[1]),["ok"])
            self.assertEqual(list(Path(dest).iterdir()),[])


if __name__ == "__main__":
    unittest.main()
