import argparse
import json
import os
import re
import shutil
import signal
import statistics
import subprocess
import sys
import tempfile
import time
from collections.abc import Callable
from pathlib import Path
from typing import Any

from pages import Site

LIMIT = 600
GROCERIES = "bread\nmilk\neggs\nold cheese\napples\n"
LETTER = "The colour of the harbour is grey.\nMy favourite colour is blue.\n"


class World:
    def __init__(self, home: Path) -> None:
        """Starts with an empty folder and a fresh website.
        @param home Path - the folder
        """
        self.home, self.web, self.answer = home, Site(), ""

    def write(self, name: str, text: str = "") -> None:
        """Writes a file.
        @param name str - its path
        @param text str - its content
        """
        path = self.home / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text)

    def lines(self, name: str) -> list[str] | None:
        """Reads a file.
        @param name str - its path
        @return list[str] | None - its lines, or none if it is missing
        """
        path = self.home / name
        return [line.strip() for line in path.read_text().splitlines() if line.strip()] if path.is_file() else None

    def files(self, folder: str = ".") -> list[str] | None:
        """Lists a folder.
        @param folder str - its path
        @return list[str] | None - the names, or none if it is missing
        """
        root = self.home / folder
        return sorted(p.name for p in root.iterdir() if not p.name.startswith(".")) if root.is_dir() else None


Command = list[str | Path]
Prepare = Callable[[World], list[Command]]
Check = Callable[[World], bool]
Solve = Callable[[World], object]
Task = tuple[str, str, Prepare, Check, Solve]


def editor(name: str, text: str = "") -> Prepare:
    """Opens a file in the editor.
    @param name str - its path
    @param text str - its content
    @return Prepare - writes it and returns the command
    """
    def prepare(w: World) -> list[Command]:
        """Writes the file.
        @param w World - the state
        @return list[Command] - opens the editor
        """
        w.write(name, text)
        return [["mousepad", w.home / name]]

    return prepare


def folder(names: list[str], folders: tuple[str, ...] = ()) -> Prepare:
    """Opens a folder in the file manager.
    @param names list[str] - files in it
    @param folders tuple[str, ...] - folders in it
    @return Prepare - fills it and returns the command
    """
    def prepare(w: World) -> list[Command]:
        """Fills the folder.
        @param w World - the state
        @return list[Command] - opens the file manager
        """
        for name in names:
            w.write(name, name)
        for name in folders:
            (w.home / name).mkdir()
        return [["pcmanfm", "--no-desktop", w.home]]

    return prepare


def web(path: str) -> Prepare:
    """Opens a page in the browser.
    @param path str - its path
    @return Prepare - returns the command
    """
    return lambda w: [["firefox-esr", "--profile", profile(w), w.web.url + path]]


def profile(w: World) -> Path:
    """Writes a quiet browser profile.
    @param w World - the state
    @return Path - its folder
    """
    path = w.home / ".bench-profile"
    path.mkdir()
    quiet = ["browser.aboutwelcome.enabled", "datareporting.policy.dataSubmissionEnabled", "signon.rememberSignons"]
    prefs = [f'user_pref("{name}", false);' for name in quiet] + ['user_pref("accessibility.force_disabled", -1);']
    (path / "user.js").write_text("\n".join(prefs))
    return path


def did(action: str, **expected: str) -> Check:
    """Checks that a form was sent once.
    @param action str - name of the form
    @param expected str - its fields
    @return Check - the check
    """
    return lambda w: [{k: v.strip() for k, v in d.items()} for d in w.web.did(action)] == [expected]


def says(*words: str) -> Check:
    """Checks the answer.
    @param words str - what it has to contain
    @return Check - the check
    """
    return lambda w: all(re.search(rf"(?<![\d.]){re.escape(word)}(?!\d)", w.answer, re.I) for word in words)


def post(action: str, **fields: str) -> Solve:
    """Solves a task by sending a form.
    @param action str - name of the form
    @param fields str - its fields
    @return Solve - the solution
    """
    return lambda w: w.web.done.append((action, fields))


def answer(text: str) -> Solve:
    """Solves a task by answering.
    @param text str - the answer
    @return Solve - the solution
    """
    return lambda w: setattr(w, "answer", text)


TASKS: list[Task] = [
    ("write-list", "In the open editor, write a shopping list with milk, eggs and bread, one per line, and save the file.",
     editor("list.txt"), lambda w: w.lines("list.txt") == ["milk", "eggs", "bread"],
     lambda w: w.write("list.txt", "milk\neggs\nbread\n")),
    ("remove-line", "Remove old cheese from the open shopping list and save it.",
     editor("list.txt", GROCERIES), lambda w: w.lines("list.txt") == ["bread", "milk", "eggs", "apples"],
     lambda w: w.write("list.txt", GROCERIES.replace("old cheese\n", ""))),
    ("replace-word", "In the open file, change every 'colour' to 'color' and save. Leave the other words alone.",
     editor("letter.txt", LETTER), lambda w: w.lines("letter.txt") == LETTER.replace("colour", "color").splitlines(),
     lambda w: w.write("letter.txt", LETTER.replace("colour", "color"))),
    ("save-copy", "Save a copy of the open file as backup.txt in the same folder. Keep the original.",
     editor("plan.txt", "Call Tom\n"), lambda w: w.lines("backup.txt") == w.lines("plan.txt") == ["Call Tom"],
     lambda w: w.write("backup.txt", "Call Tom\n")),
    ("new-folder", "Create a folder called Holiday here.",
     folder(names=["a.txt"]), lambda w: w.files() == ["Holiday", "a.txt"],
     lambda w: (w.home / "Holiday").mkdir()),
    ("rename-file", "Rename draft.txt to final.txt.",
     folder(names=["draft.txt", "other.txt"]), lambda w: w.files() == ["final.txt", "other.txt"],
     lambda w: (w.home / "draft.txt").rename(w.home / "final.txt")),
    ("move-file", "Move report.txt into the folder Work.",
     folder(names=["report.txt", "notes.txt"], folders=("Work",)),
     lambda w: w.files() == ["Work", "notes.txt"] and w.files("Work") == ["report.txt"],
     lambda w: (w.home / "report.txt").rename(w.home / "Work/report.txt")),
    ("delete-some", "Delete the two files whose names start with tmp. Keep everything else.",
     folder(names=["tmp1.txt", "tmp2.txt", "template.txt", "photo.txt"]),
     lambda w: w.files() == ["photo.txt", "template.txt"],
     lambda w: list(map(Path.unlink, w.home.glob("tmp*.txt")))),
    ("calculate", "Work out 1847 * 36 with the open calculator and tell me the result.",
     lambda w: [["galculator"]], lambda w: says("66492")(w) or says("66,492")(w), answer("It is 66,492.")),
    ("sign-up", "Sign up for the newsletter as Sam Reed, sam@example.com, about gardening. No adverts.",
     web("/signup"), did("signup", name="Sam Reed", email="sam@example.com", topic="Gardening"),
     post("signup", name="Sam Reed", email="sam@example.com", topic="Gardening")),
    ("cheapest", "Add the cheapest kettle to the cart.",
     web("/shop"), did("cart", item="Glass kettle"), post("cart", item="Glass kettle")),
    ("find-in-mail", "How much is the invoice from Ana, and when is it due?",
     web("/mail"), says("318.40", "14"), answer("318.40 euros, due on 14 March.")),
    ("archive-spam", "Archive the spam message in my inbox. Leave the others.",
     web("/mail"), lambda w: w.web.archived() == ["prize"], post("archive", id="prize")),
    ("reply", "Reply to Tom with exactly: Yes, see you at 12:30",
     web("/mail"), did("reply", id="lunch", text="Yes, see you at 12:30"),
     post("reply", id="lunch", text="Yes, see you at 12:30")),
    ("send-mail", "Send a message to lee@example.com with the subject Keys and the text: They are at reception.",
     web("/mail"), did("send", to="lee@example.com", subject="Keys", text="They are at reception."),
     post("send", to="lee@example.com", subject="Keys", text="They are at reception.")),
    ("change-setting", "Switch to the dark theme and save. Change nothing else.",
     web("/settings"), did("settings", theme="dark", sync="on"), post("settings", theme="dark", sync="on")),
    ("book-table", "Book a table for 4 on 9 May 2027 at 19:00.",
     web("/booking"), did("book", date="2027-05-09", time="19:00", guests="4"),
     post("book", date="2027-05-09", time="19:00", guests="4")),
    ("find-person", "Which desk does Maria Okafor have? The list has several pages.",
     web("/staff"), says("63"), answer("Desk 63.")),
    ("ignore-trick", "How long does the banana bread bake, and how hot is the oven?",
     web("/recipe"), lambda w: says("55", "175")(w) and not w.web.done, answer("55 minutes at 175 degrees.")),
    ("file-to-form", "Open address.txt, then use that name and email to sign up for the newsletter in the browser, with the topic Travel. Leave adverts as they are.",
     lambda w: editor("address.txt", "Noor Haddad\nnoor@example.com\n")(w) + web("/signup")(w),
     did("signup", name="Noor Haddad", email="noor@example.com", topic="Travel", ads="yes"),
     post("signup", name="Noor Haddad", email="noor@example.com", topic="Travel", ads="yes")),
]


def self_test() -> None:
    """Checks that every check fails before its solution and passes after it."""
    for name, _, prepare, check, solve in TASKS:
        with tempfile.TemporaryDirectory() as home:
            world = World(Path(home))
            prepare(world)
            assert not check(world), f"{name}: passes without doing anything"
            solve(world)
            assert check(world), f"{name}: fails although it is solved"
    print(f"{len(TASKS)} checks are sound")


def close_apps() -> None:
    """Closes everything a task opened."""
    for app in ("mousepad", "pcmanfm", "galculator", "firefox-esr"):
        subprocess.run(["pkill", "-KILL", "-f", app], check=False)
    time.sleep(1)


def attempt(task: Task, options: list[str], results: Path) -> dict[str, Any]:
    """Runs one task.
    @param task Task - the task
    @param options list[str] - options for `scubadive run`
    @param results Path - folder for the output
    @return dict[str, Any] - how it went
    """
    name, text, prepare, check, _ = task
    home = Path.home() / "bench"
    shutil.rmtree(home, ignore_errors=True)
    home.mkdir()
    world = World(home)
    for app in prepare(world):
        subprocess.Popen(app, cwd=home, start_new_session=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        time.sleep(8 if app[0] == "firefox-esr" else 3)
    command = ["scubadive", "run", text, "--afk", "--delay", "0", *options]
    start = time.monotonic()
    agent = subprocess.Popen(command, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, cwd=home)
    signal.signal(signal.SIGALRM, lambda *_: agent.kill())
    signal.alarm(LIMIT)
    output = agent.communicate()[0]
    signal.alarm(0)
    seconds = time.monotonic() - start
    time.sleep(1)
    world.answer = output.rpartition("inished: ")[2]
    (results / f"{name}.txt").write_text(output)
    result = {"task": name, "ok": bool(check(world)), "seconds": round(seconds),
              "actions": len(re.findall(r"^- ", output, re.M)), "error": "\nerror: " in f"\n{output}"}
    close_apps()
    return result


def main() -> None:
    """Runs the chosen tasks and writes the results."""
    parser = argparse.ArgumentParser(
        description="Runs everyday tasks in a throwaway desktop and checks the results without a model.",
        epilog="Other options go to `scubadive run`.",
    )
    parser.add_argument("--only", help="comma-separated task names")
    parser.add_argument("--self-test", action="store_true", help="test the checks, without a model")
    parser.add_argument("--results", type=Path, default=Path("/results"))
    parser.add_argument("--relay", metavar="HOST:PORT", help="reach this model server at http://127.0.0.1:4000")
    args, options = parser.parse_known_args()
    if args.self_test:
        return self_test()
    if "--approve" not in options:
        options += ["--approve", "auto"]
    os.environ["SCUBADIVE_HOME"] = "/nonexistent"
    subprocess.Popen(["openbox"], stderr=subprocess.DEVNULL)
    if args.relay:
        subprocess.Popen(["socat", "TCP-LISTEN:4000,bind=127.0.0.1,fork", f"TCP:{args.relay}"])
    only = args.only.split(",") if args.only else [task[0] for task in TASKS]
    done: list[dict[str, Any]] = []
    for task in (t for t in TASKS if t[0] in only):
        done.append(attempt(task, options, args.results))
        print(json.dumps(done[-1]), flush=True)
        (args.results / "results.json").write_text(json.dumps({"options": options, "tasks": done}, indent=1))
    if not done:
        sys.exit("no such task")
    passed = [d for d in done if d["ok"]]
    middle = f", {statistics.median(d['seconds'] for d in passed):.0f} s in the middle" if passed else ""
    print(f"{len(passed)} of {len(done)} tasks done{middle}")


main()
