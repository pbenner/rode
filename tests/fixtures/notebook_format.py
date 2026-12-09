"""Pure text-notebook fixture for the generic extension codec UI contract."""

import json
import sys

request = json.load(sys.stdin)
reply = {"api": 1}
if request["operation"] == "notebook.decode":
    reply["text"] = json.dumps(
        dict(
            nbformat=4,
            nbformat_minor=5,
            metadata={"kernelspec": {"name": "python3", "language": "python"}},
            cells=[
                dict(
                    id="source",
                    cell_type="code",
                    metadata={},
                    source=request["text"],
                    outputs=[],
                    execution_count=None,
                )
            ],
        )
    )
elif request["operation"] == "test.task":
    assert request["text"] == ""
    assert request["document"]["modified"] is False
    assert len(request["document"]["revision"]) == 64
    reply["terminal"] = [
        sys.executable,
        "-c",
        "from pathlib import Path; Path('extension-task.done').write_text('done')",
    ]
else:
    book = json.loads(request["text"])
    assert all(not c.get("outputs") for c in book["cells"])
    reply["text"] = "".join(c["source"] for c in book["cells"])
json.dump(reply, sys.stdout)
