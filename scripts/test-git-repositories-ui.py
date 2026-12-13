#!/usr/bin/env python3
"""Select nested repositories without changing the local or SSH project folder."""

import hashlib
import os
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
CASE = os.environ.get("RODE_GIT_REPOSITORY_UI_CASE", "local")
assert CASE in {"local", "russh", "openssh"}
os.environ["RODE_UI_ARTIFACTS"] = str(ROOT / "target/git-repositories-ui" / CASE)
from ui_fixture import native_session, project_args
from ui_harness import fixture_directory, fixture_environment, key

with fixture_directory(prefix="rgit-") as base:
    # Keep upward Git discovery inside the private fixture, including over SSH.
    (base / ".git").write_text("gitdir: missing-fixture-repository\n")
    project = base / "project"
    project.mkdir()
    (project / "notes.txt").write_text("Parent project file\n")
    outside = base / "outside"
    outside.mkdir()
    (project / "outside-link").symlink_to(outside, target_is_directory=True)
    environment = fixture_environment(base, GIT_CONFIG_NOSYSTEM="1")

    def git(directory, *args):
        return subprocess.check_output(
            ["git", "-C", str(directory), *args], env=environment, text=True, timeout=10
        ).strip()

    first, second = project / "repo one's", project / "repo two"
    for repository in (first, second):
        repository.mkdir()
        git(repository, "init", "-q", "-b", "main")
        git(repository, "config", "user.name", "Repository Fixture")
        git(repository, "config", "user.email", "repository@example.invalid")
        git(repository, "config", "commit.gpgsign", "false")
        (repository / "tracked.txt").write_text("Original\n")
        git(repository, "add", "tracked.txt")
        git(repository, "commit", "-q", "-m", "Initial")
        (repository / "tracked.txt").write_text("Modified\n")

    args = project_args(project, remote=CASE != "local")
    if CASE != "local":
        args += ["--ssh-backend", CASE]

    def show_git(ui):
        key("g", ("Control_L", "Shift_L"))
        ui.control("git-repository-choose")
        assert ui.layout()["project"]["root"] == str(project)

    def enter_folder(ui, path):
        ui.click("file-picker-row:" + hashlib.sha256(str(path).encode()).hexdigest())
        key("Right")
        ui.value("file-dialog-directory", path)

    def selected(ui, path):
        ui.absent("file-dialog-submit")
        ui.value("git-repository", path)
        ui.control("git-network-Fetch")
        assert ui.layout()["project"]["root"] == str(project)

    with native_session(args, environment, project, "select") as ui:
        show_git(ui)
        ui.click("git-repository-choose")
        ui.value("file-dialog-directory", project)
        ui.absent(
            "file-picker-row:" + hashlib.sha256(str(project / "notes.txt").encode()).hexdigest()
        )
        enter_folder(ui, first)
        ui.click("file-dialog-submit")
        selected(ui, first)
        ui.click("git-stage-all")
        ui.wait(
            lambda: git(first, "diff", "--cached", "--name-only") == "tracked.txt",
            "Nested file was not staged",
        )
        assert git(second, "diff", "--cached", "--name-only") == ""
        ui.edit("git-commit-message", "Commit in selected repository")
        ui.click("git-commit")
        ui.wait(
            lambda: git(first, "log", "-1", "--format=%s") == "Commit in selected repository",
            "Commit used the wrong repository",
        )
        assert git(second, "log", "-1", "--format=%s") == "Initial"
        assert not (project / ".git").exists()

        ui.edit("git-commit-message", "Keep this draft")
        ui.click("git-repository-choose")
        ui.value("file-dialog-directory", first)
        ui.click("file-dialog-up")
        ui.value("file-dialog-directory", project)
        enter_folder(ui, second)
        ui.click("file-dialog-submit")
        selected(ui, second)
        ui.value("git-commit-message-value", "Keep this draft")

        ui.click("git-repository-choose")
        ui.value("file-dialog-directory", second)
        ui.edit("file-dialog-location", str(project / "outside-link"))
        ui.click("file-dialog-browse")
        ui.value("file-dialog-directory", outside)
        ui.control("file-dialog-submit", enabled=False)
        ui.click("file-dialog-cancel")
        selected(ui, second)

    with native_session(args, environment, project, "restore") as ui:
        show_git(ui)
        selected(ui, second)
        ui.click("git-repository-project")
        ui.value("git-repository", project)
        ui.absent("git-repository-project")
        assert not (project / ".git").exists()

print(
    f"Git repositories ({CASE}): native folder selection, isolated stage/commit, draft preservation, canonical boundaries, persistence and reset passed."
)
