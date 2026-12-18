"""Render authoritative eonRS records and documents as read-only Obsidian notes.

The sources stay authoritative; every note is a regenerated view. Subcommands:

    bug-lab   <registry.sqlite3> <folder> [--evidence-index CSV] [--origin TEXT]
        Issues, cases, known issues, verified findings and sanitized packets.
    knowledge <folder> --doc FILE [--doc FILE ...] [--records PATH] [--origin TEXT]
        Repository documents (links rewritten for the vault) and Game Knowledge
        records in the format `eonrs-cli --records-path` reads.
    captures  <capture-folder> <folder>
        Gameplay reports from Launcher "Capture performance" files.

Each target folder must be new or hold a previous export of the same kind (it
carries a marker file). Anything else is refused, so hand-written notes are
never removed. Edit the source, never the generated note.
"""

import argparse
import csv
from contextlib import nullcontext
import hashlib
import json
import os
import pathlib
import re
import shutil
import sqlite3
import statistics
import sys
import tempfile

MARKER = ".eonrs-generated-view"
CLOSED = {"fixed", "verified", "closed", "wontfix", "duplicate"}
PACKET_BUG_FIELDS = ("id", "title", "category", "severity", "status", "expected", "actual", "reproduction")
PATH_PATTERN = re.compile(r"(?:(?<![A-Za-z])[A-Za-z]:[\\/]|(?<!:)\\\\|(?<![/\w])/(?:Users|home)/)[^\s\"'`|)]*")
VERIFIED = ("STATIC_VERIFIED", "RUNTIME_VERIFIED")
BULK_RECORD_FILES = {"auto_clones.json", "auto_thunks.json"}


# ----------------------------------------------------------------- helpers

def scrub(text):
    """Replace anything that looks like a local path with a placeholder."""
    return PATH_PATTERN.sub("<path>", text) if isinstance(text, str) else text


def cell(text):
    return scrub(str(text if text is not None else "")).replace("|", "\\|").replace("\n", " ")


def bullet_list(items):
    items = [scrub(str(i)) for i in items or [] if i is not None]
    return "\n".join(f"- {i}" for i in items) if items else "_None recorded._"


def frontmatter(fields):
    lines = ["---"]
    for key, value in fields.items():
        if isinstance(value, list):
            lines.append(f"{key}:")
            lines.extend(f"  - {json.dumps(v)}" for v in value)
        else:
            lines.append(f"{key}: {json.dumps(value)}")
    lines.append("---")
    return "\n".join(lines)


def banner(source, digest, origin=""):
    origin = f" Origin: {origin}." if origin else ""
    return (
        "> [!info] Generated view\n"
        f"> Exported from {source} (`sha256:{digest[:12]}`).{origin} "
        "Edit the source, not this note.\n"
    )


def sha256_bytes(data):
    return hashlib.sha256(data).hexdigest()


def safe_name(text):
    return re.sub(r'[\\/:*?"<>|#^\[\]]', "-", text).strip() or "untitled"


class Staging:
    """Write into a temporary folder, then replace a previous export of the same kind."""

    def __init__(self, target, kind):
        self.target = pathlib.Path(target)
        self.kind = kind
        marker = self.target / MARKER
        if self.target.exists() and any(self.target.iterdir()):
            if not marker.exists():
                sys.exit(f"refusing to replace {self.target}: it is not a previous generated export")
            previous = json.loads(marker.read_text(encoding="utf-8")).get("kind", "bug-lab")
            if previous != kind:
                sys.exit(f"refusing to replace {self.target}: it holds a {previous} export, not {kind}")
        self.root = pathlib.Path(tempfile.mkdtemp(prefix="eonrs-notes-"))

    def write(self, relative, text):
        path = self.root / relative
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8", newline="\n")

    def commit(self, info):
        try:
            self.write(MARKER, json.dumps({"kind": self.kind, **info}, sort_keys=True) + "\n")
            if self.target.exists():
                shutil.rmtree(self.target)
            self.target.parent.mkdir(parents=True, exist_ok=True)
            shutil.move(str(self.root), str(self.target))
        finally:
            if self.root.exists():
                shutil.rmtree(self.root)
        print(json.dumps({"kind": self.kind, "target": self.target.name, **info}, sort_keys=True))


# ----------------------------------------------------------------- bug lab

class Registry:
    def __init__(self, path, evidence_index=None, vault_target=None):
        uri = f"file:{pathlib.Path(path).resolve().as_posix()}?mode=ro"
        db = sqlite3.connect(uri, uri=True)
        self.records = {}
        for kind, ident, data in db.execute("select kind, id, data from records"):
            self.records.setdefault(kind, {})[ident] = json.loads(data)
        db.close()
        self.sha256 = sha256_bytes(pathlib.Path(path).read_bytes())
        self.archived = {}
        if evidence_index:
            index = pathlib.Path(evidence_index).resolve()
            for row in csv.DictReader(open(index, encoding="utf-8")):
                archived = index.parent / row["archive_path"]
                self.archived[row["id"]] = (archived, row.get("matches_recorded", ""))
        self.vault_target = pathlib.Path(vault_target).resolve() if vault_target else None

    def kind(self, name):
        return self.records.get(name, {})

    def cases_for(self, bug_id):
        return [c for c in self.kind("case").values() if bug_id in (c.get("bug_ids") or [])]

    def trail(self, bug_id):
        cases = self.cases_for(bug_id)
        case_ids = {c["id"] for c in cases}
        runs = {r["id"] for r in self.kind("run").values() if r.get("case_id") in case_ids}
        attempts = [a for a in self.kind("attempt").values() if a.get("run_id") in runs]
        ids = {a["id"] for a in attempts}
        evidence = [e for e in self.kind("evidence").values() if e.get("attempt_id") in ids]
        verifications = [v for v in self.kind("verification").values() if v.get("attempt_id") in ids]
        return cases, attempts, evidence, verifications

    def evidence_link(self, evidence, note_dir):
        """Relative link from a note to the archived evidence, when an index was given."""
        found = self.archived.get(evidence["id"])
        if not found or not self.vault_target:
            return ""
        archived, matches = found
        rel = os.path.relpath(archived, self.vault_target / note_dir).replace(os.sep, "/")
        check = {"True": " ✓", "False": " ✗ hash differs"}.get(str(matches), "")
        return f"[archived]({rel.replace(' ', '%20')}){check}"


def bug_note(reg, bug, origin):
    cases, attempts, evidence, verifications = reg.trail(bug["id"])
    status = bug.get("status", "unknown")
    reproduction = bug.get("reproduction")
    out = [
        frontmatter({
            "id": bug["id"], "title": bug.get("title", ""), "status": status,
            "severity": bug.get("severity", ""), "category": bug.get("category", ""),
            "source": "bug-lab", "generated": True,
            "tags": ["eonrs/issue", f"status/{status}"],
        }),
        f"# {bug['id']}: {scrub(bug.get('title', ''))}",
        banner("the Bug Lab registry", reg.sha256, origin),
        f"**Status:** {status} · **Severity:** {bug.get('severity', '')} · **Category:** {bug.get('category', '')}",
        "", "## Description", scrub(bug.get("description", "")),
        "", "## Expected", scrub(bug.get("expected", "")),
        "", "## Actual", scrub(bug.get("actual", "")),
        "", "## Reproduction", bullet_list(reproduction if isinstance(reproduction, list) else [reproduction]),
        "", "## Status history", "| When | Status | Note |", "| --- | --- | --- |",
    ]
    out += [f"| {cell(e.get('at'))} | {cell(e.get('status'))} | {cell(e.get('note'))} |" for e in bug.get("history") or []]
    out += ["", "## Cases"]
    out += [f"- [[{c['id']}]] {scrub(c.get('title', ''))}" for c in cases] or ["_No linked case._"]
    out += ["", "## Verification", "| Id | Kind | Outcome | Note |", "| --- | --- | --- | --- |"]
    out += [f"| {cell(v['id'])} | {cell(v.get('kind'))} | {cell(v.get('outcome'))} | {cell(v.get('note'))} |"
            for v in sorted(verifications, key=lambda v: v["id"])]
    out += ["", f"## Evidence ({len(evidence)} records across {len(attempts)} attempts)",
            "| Id | Kind | SHA-256 | Copy | Description |", "| --- | --- | --- | --- | --- |"]
    out += [f"| {cell(e['id'])} | {cell(e.get('kind'))} | `{(e.get('sha256') or '')[:12]}` | "
            f"{reg.evidence_link(e, 'issues')} | {cell(e.get('description'))} |"
            for e in sorted(evidence, key=lambda e: e["id"])]
    if status not in CLOSED:
        out += ["", f"Investigation packet: [[{bug['id']} packet]]"]
    return "\n".join(out) + "\n"


def case_note(reg, case, origin):
    out = [
        frontmatter({"id": case["id"], "title": case.get("title", ""), "source": "bug-lab",
                     "generated": True, "tags": ["eonrs/case"]}),
        f"# {case['id']}: {scrub(case.get('title', ''))}",
        banner("the Bug Lab registry", reg.sha256, origin),
        "Issues: " + (", ".join(f"[[{b}]]" for b in case.get("bug_ids") or []) or "_none_"),
        "", "## Prerequisites", bullet_list(case.get("prerequisites")),
        "", "## Instructions", bullet_list(case.get("instructions")),
        "", "## Acceptance criteria", bullet_list(case.get("acceptance_criteria")),
        "", "## Required evidence", bullet_list(case.get("required_evidence")),
        "", "## Required verification", bullet_list(case.get("required_verification")),
    ]
    return "\n".join(out) + "\n"


def packet(reg, bug, origin):
    """Allowlisted, path-free summary meant to be pasted into an AI investigation."""
    cases, _attempts, evidence, verifications = reg.trail(bug["id"])
    body = {
        "packet_version": 1,
        "source": {"registry_sha256": reg.sha256},
        "issue": {k: scrub(bug.get(k)) for k in PACKET_BUG_FIELDS},
        "history": [{"at": e.get("at"), "status": e.get("status"), "note": scrub(e.get("note"))}
                    for e in bug.get("history") or []],
        "cases": [{"id": c["id"], "title": scrub(c.get("title")),
                   "acceptance_criteria": [scrub(x) for x in c.get("acceptance_criteria") or []],
                   "required_evidence": c.get("required_evidence") or []} for c in cases],
        "evidence": [{"id": e["id"], "kind": e.get("kind"), "sha256": e.get("sha256")}
                     for e in sorted(evidence, key=lambda e: e["id"])],
        "verifications": [{"id": v["id"], "kind": v.get("kind"), "outcome": v.get("outcome"),
                           "note": scrub(v.get("note"))} for v in verifications],
    }
    return "\n".join([
        frontmatter({"id": f"{bug['id']}-packet", "issue": bug["id"], "source": "bug-lab",
                     "generated": True, "tags": ["eonrs/packet"]}),
        f"# {bug['id']} investigation packet",
        banner("the Bug Lab registry", reg.sha256, origin),
        f"Issue: [[{bug['id']}]]. Fields are allowlisted and local paths are replaced with `<path>`. "
        "Evidence files are referenced by id and hash only. Review before sharing.",
        "", "```json", json.dumps(body, indent=2, ensure_ascii=False), "```", "",
    ])


def bug_lab_indexes(reg, origin):
    bugs = sorted(reg.kind("bug").values(), key=lambda b: b["id"])
    issues = [frontmatter({"source": "bug-lab", "generated": True, "tags": ["eonrs/index"]}),
              "# Known issues", banner("the Bug Lab registry", reg.sha256, origin)]
    for heading, group in (("Unresolved", [b for b in bugs if b.get("status") not in CLOSED]),
                           ("Resolved", [b for b in bugs if b.get("status") in CLOSED])):
        issues += ["", f"## {heading}", "| Issue | Status | Severity | Category | Latest note |",
                   "| --- | --- | --- | --- | --- |"]
        for b in group:
            latest = (b.get("history") or [{}])[-1].get("note", "")
            issues.append(f"| [[{b['id']}]] {cell(b.get('title'))} | {cell(b.get('status'))} | "
                          f"{cell(b.get('severity'))} | {cell(b.get('category'))} | {cell(latest)[:240]} |")
    attempt_bug = {a["id"]: b["id"] for b in bugs for a in reg.trail(b["id"])[1]}
    findings = [frontmatter({"source": "bug-lab", "generated": True, "tags": ["eonrs/index"]}),
                "# Verified findings", banner("the Bug Lab registry", reg.sha256, origin),
                "Verification records with outcome `passed`. Other outcomes stay on the issue note.", "",
                "| Verification | Issue | Kind | Criteria | Note |", "| --- | --- | --- | --- | --- |"]
    for v in sorted(reg.kind("verification").values(), key=lambda v: v["id"]):
        if v.get("outcome") == "passed":
            issue = attempt_bug.get(v.get("attempt_id"))
            link = f"[[{issue}]]" if issue else "_session only_"
            findings.append(f"| {cell(v['id'])} | {link} | {cell(v.get('kind'))} | "
                            f"{cell('; '.join(v.get('criteria') or []))} | {cell(v.get('note'))} |")
    return "\n".join(issues) + "\n", "\n".join(findings) + "\n"


def export_bug_lab(args):
    reg = Registry(args.registry, args.evidence_index, args.target)
    out = Staging(args.target, "bug-lab")
    for bug in reg.kind("bug").values():
        out.write(f"issues/{bug['id']}.md", bug_note(reg, bug, args.origin))
        if bug.get("status") not in CLOSED:
            out.write(f"packets/{bug['id']} packet.md", packet(reg, bug, args.origin))
    for case in reg.kind("case").values():
        out.write(f"cases/{case['id']}.md", case_note(reg, case, args.origin))
    issues, findings = bug_lab_indexes(reg, args.origin)
    out.write("Known issues.md", issues)
    out.write("Verified findings.md", findings)
    out.commit({"registry_sha256": reg.sha256, "records": {k: len(v) for k, v in reg.records.items()},
                "archived_evidence": len(reg.archived)})


# ----------------------------------------------------------------- knowledge

LINK = re.compile(r"\[([^\]]+)\]\(([^)\s]+)\)")


def heading_map(path):
    """GitHub-style anchor slug -> heading text, so anchors become Obsidian heading links."""
    found = {}
    for line in path.read_text(encoding="utf-8").splitlines():
        if line.startswith("#"):
            text = line.lstrip("#").strip()
            slug = re.sub(r"[^\w\- ]", "", text.lower()).replace(" ", "-")
            found.setdefault(slug, text)
    return found


def convert_doc(path, exported, origin):
    """Copy one repository document, turning links between exported docs into wiki links."""
    text = path.read_text(encoding="utf-8")
    digest = sha256_bytes(text.encode("utf-8"))

    def relink(match):
        label, target = match.group(1), match.group(2)
        if re.match(r"[a-z]+:", target):
            return match.group(0)
        file_part, _, anchor = target.partition("#")
        resolved = (path.parent / file_part).resolve() if file_part else path
        if anchor and resolved.is_file():
            anchor = heading_map(resolved).get(anchor, anchor)
        if not file_part:
            return f"[[#{anchor}|{label}]]" if anchor else label
        if resolved in exported:
            name = exported[resolved]
            return f"[[{name}#{anchor}|{label}]]" if anchor else f"[[{name}|{label}]]"
        return f"{label} (repository: `{file_part}`)"

    body = LINK.sub(relink, text)
    lines = body.splitlines()
    head = [frontmatter({"source": "eonRS repository", "document": path.name, "generated": True,
                         "tags": ["eonrs/knowledge"]})]
    if lines and lines[0].startswith("# "):
        head.append(lines.pop(0))
    head.append(banner(f"repository document `{path.name}`", digest, origin))
    return "\n".join(head + lines) + "\n", digest


def load_records(path):
    path = pathlib.Path(path)
    root = path if path.is_dir() else path.parent
    files = [root / "records.json"] if (root / "records.json").is_file() else []
    if (root / "records").is_dir():
        files += sorted((root / "records").glob("*.json"))
    loaded = []
    digest = hashlib.sha256()
    for f in files:
        data = f.read_bytes()
        digest.update(f.name.encode() + b"\0" + data)
        doc = json.loads(data)
        loaded.append((f.name, doc.get("records", []) if isinstance(doc, dict) else doc))
    return loaded, digest.hexdigest()


def address_text(record):
    addr = record.get("address") or {}
    value = addr.get("value")
    if value is None:
        return ""
    module = addr.get("module") or ""
    return f"{module} 0x{value:08X}" if module else f"0x{value:08X}"


def record_note(record, digest, origin):
    status = record.get("status", "")
    legacy_runtime = status == "RUNTIME_VERIFIED"
    out = [
        frontmatter({"id": record["id"], "kind": record.get("kind", ""), "status": status,
                     "game": record.get("game", ""), "version": record.get("version", ""),
                     "source": "game-knowledge", "generated": True,
                     "tags": ["eonrs/knowledge-record", f"status/{status.lower()}"]}),
        f"# {scrub(record.get('name', record['id']))}",
        banner("Game Knowledge records", digest, origin),
        f"`{record['id']}` · **{record.get('kind', '')}** · **{status}**"
        + (f" · {address_text(record)}" if address_text(record) else ""),
    ]
    if legacy_runtime:
        out += ["", "> [!warning] Runtime status is from a legacy runtime, not the native one."]
    for heading, key in (("Summary", "summary"), ("Uncertainty", "uncertainty"),
                         ("Calling convention", "calling_convention"), ("Size", "size")):
        if record.get(key):
            out += ["", f"## {heading}", scrub(str(record[key]))]
    if record.get("fields"):
        out += ["", "## Fields", "| Offset | Name | Type | Status |", "| --- | --- | --- | --- |"]
        for f in record["fields"]:
            if not isinstance(f, dict):
                out.append(f"|  | {cell(f)} |  |  |")
                continue
            off = f.get("offset")
            out.append(f"| {cell(hex(off) if isinstance(off, int) else off)} | {cell(f.get('name'))} | "
                       f"{cell(f.get('type'))} | {cell(f.get('status'))} |")
    for heading, key in (("Questions", "questions"), ("Relationships", "relationships")):
        if record.get(key):
            out += ["", f"## {heading}", bullet_list(
                [json.dumps(x, ensure_ascii=False) if isinstance(x, dict) else x for x in record[key]])]
    if record.get("provenance"):
        out += ["", "## Provenance", "| Source | Revision | Location | Licence |", "| --- | --- | --- | --- |"]
        for p in record["provenance"]:
            out.append(f"| {cell(p.get('repository'))} {cell(p.get('path'))} | {cell(str(p.get('revision', ''))[:20])} | "
                       f"{cell(p.get('location'))} | {cell(p.get('license'))} |")
    if record.get("verification_evidence"):
        out += ["", "## Verification evidence", "| Kind | SHA-256 | Note |", "| --- | --- | --- |"]
        for e in record["verification_evidence"]:
            out.append(f"| {cell(e.get('kind'))} | `{str(e.get('sha256') or '')[:12]}` | "
                       f"{cell(e.get('note') or e.get('description') or '')} |")
    return "\n".join(out) + "\n"


def shard_note(name, records, digest, origin):
    rows = sorted(records, key=lambda r: (r.get("address") or {}).get("value") or 0)
    out = [frontmatter({"source": "game-knowledge", "file": name, "generated": True,
                        "tags": ["eonrs/knowledge-records"]}),
           f"# Records: {name}", banner("Game Knowledge records", digest, origin),
           "`RUNTIME_VERIFIED` here means a legacy runtime observation.", "",
           "| Id | Name | Address | Status | Summary |", "| --- | --- | --- | --- | --- |"]
    out += [f"| {cell(r['id'])} | {cell(r.get('name'))} | {cell(address_text(r))} | {cell(r.get('status'))} | "
            f"{cell(r.get('summary'))[:200]} |" for r in rows]
    return "\n".join(out) + "\n"


def export_knowledge(args):
    out = Staging(args.target, "knowledge")
    docs = [pathlib.Path(d).resolve() for d in args.doc]
    exported = {d: d.stem.replace("_", " ").title() if d.stem.isupper() else d.stem for d in docs}
    info = {"documents": {}, "records": 0}
    for d in docs:
        text, digest = convert_doc(d, exported, args.origin)
        out.write(f"{exported[d]}.md", text)
        info["documents"][d.name] = digest
    if args.records:
        loaded, digest = load_records(args.records)
        summary = [frontmatter({"source": "game-knowledge", "generated": True, "tags": ["eonrs/index"]}),
                   "# Game Knowledge records", banner("Game Knowledge records", digest, args.records_origin),
                   "Counts per record file. Bulk files are counted only; authored records have notes; "
                   "area files have one table each. `RUNTIME_VERIFIED` here means a legacy runtime observation.",
                   "", "| File | Records | Statuses | View |", "| --- | ---: | --- | --- |"]
        for name, records in loaded:
            statuses = {}
            for r in records:
                statuses[r.get("status", "")] = statuses.get(r.get("status", ""), 0) + 1
            status_text = ", ".join(f"{k} {v}" for k, v in sorted(statuses.items()))
            if name in BULK_RECORD_FILES:
                view = "counted only"
            elif name == "records.json":
                for r in records:
                    out.write(f"records/{safe_name(r['id'])}.md", record_note(r, digest, args.records_origin))
                view = "notes in `records/`"
            else:
                title = f"Records - {pathlib.Path(name).stem}"
                out.write(f"records/{title}.md", shard_note(name, records, digest, args.records_origin))
                view = f"[[{title}]]"
            summary.append(f"| {name} | {len(records)} | {status_text} | {view} |")
            info["records"] += len(records)
        authored = [r for n, recs in loaded if n == "records.json" for r in recs]
        summary += ["", "## Authored records", "| Record | Kind | Status | Address |", "| --- | --- | --- | --- |"]
        summary += [f"| [[{safe_name(r['id'])}]] {cell(r.get('name'))} | {cell(r.get('kind'))} | "
                    f"{cell(r.get('status'))} | {cell(address_text(r))} |"
                    for r in sorted(authored, key=lambda r: r["id"])]
        out.write("Game Knowledge records.md", "\n".join(summary) + "\n")
        info["records_sha256"] = digest
    out.commit(info)


# ----------------------------------------------------------------- captures

FRAME_WINDOW = re.compile(r"^profile VBlank (\d+)-(\d+): (\d+\.\d+) ms/VBlank wall")
SLOW_CASE = "native-sustained-guest-slowdown"


def parse_capture(data):
    header, presents, profiles, windows = {}, [], 0, {}
    lines = data.decode("utf-8-sig", errors="replace").splitlines()
    for line in lines:
        if line.startswith("eonrs-perf "):
            parts = line.split()
            header = {"format": " ".join(parts[:2])}
            header.update(p.split("=", 1) for p in parts[2:] if "=" in p)
        elif line.startswith("perf-present "):
            presents.append({k: int(v) for k, v in (p.split("=", 1) for p in line.split()[1:] if "=" in p)
                             if v.lstrip("-").isdigit()})
        elif line.startswith("profile VBlank "):
            profiles += 1
            match = FRAME_WINDOW.match(line)
            if match:
                lo, hi, ms = match.groups()
                if int(lo) >= 60 and int(hi) - int(lo) == 60:
                    windows[int(lo)] = float(ms)
    # Two or more consecutive blocks materially above the 60 Hz budget.
    slow = any(ms >= 20 and windows.get(lo + 60, 0) >= 20 for lo, ms in windows.items())
    finished = bool(lines and re.fullmatch(r"capture-end exit=-?\d+", lines[-1]))
    return header, presents, profiles, slow, finished


def capture_note(path, digest, header, presents, profiles, slow):
    usable = [p for p in presents if p.get("seq", 0) > 0][1:]
    intervals = sorted(p["interval_us"] for p in usable if "interval_us" in p)
    out = [frontmatter({"id": path.stem, "source": "launcher-capture", "generated": True,
                        "format": header.get("format", "unknown"), "tags": ["eonrs/gameplay-report"]}),
           f"# Gameplay report {path.stem}", banner("a Launcher performance capture", digest),
           "", "## Settings", "| Setting | Value |", "| --- | --- |"]
    out += [f"| {cell(k)} | {cell(v)} |" for k, v in header.items() if k not in {"format", "ordered_mods_hex"}]
    configuration = capture_configuration(header)
    if configuration is None:
        out.append("| Build/profile and ordered mod identity | Incomplete |")
    else:
        out.append(f"| Ordered mods | {cell(', '.join(configuration['ordered_mods']) or 'None')} |")
    out += ["", "## Measurements", "| Measure | Value |", "| --- | --- |",
            f"| Presentation records | {len(presents)} |", f"| Profiler records | {profiles} |"]
    if intervals:
        p95 = intervals[min(len(intervals) - 1, int(len(intervals) * 0.95))]
        vblanks = [p["guest_vblank"] for p in presents if "guest_vblank" in p]
        out += [f"| Present interval median (ms) | {statistics.median(intervals) / 1000:.2f} |",
                f"| Present interval p95 (ms) | {p95 / 1000:.2f} |",
                f"| Present interval max (ms) | {intervals[-1] / 1000:.2f} |",
                f"| Guest VBlank range | {min(vblanks)}–{max(vblanks)} |" if vblanks else "| Guest VBlank range | n/a |"]
    out += ["", "Sequence zero and the first interval are excluded, as in "
            "`docs/research/investigations/scene-performance.md`. The capture file stays in the work folder."]
    if slow:
        out += ["", "Observed sustained guest slowdown, as in the opening performance investigation. "
                "This matches a timing symptom. The capture does not identify the scene or establish the cause."]
    return "\n".join(out) + "\n", header, intervals


def capture_configuration(header):
    keys = ("title", "gpu", "mute", "scale", "layout", "fullscreen", "profile_sha256")
    if not all(header.get(key) for key in keys):
        return None
    if any(not re.fullmatch(r"[0-9a-f]{64}", header.get(key, "")) for key in ("boot_sha256", "profile_sha256")):
        return None
    try:
        mods = json.loads(bytes.fromhex(header.get("ordered_mods_hex", "")))
    except (ValueError, UnicodeError):
        return None
    if not isinstance(mods, list) or any(not isinstance(mod, str) for mod in mods):
        return None
    return {**{key: header[key] for key in keys}, "ordered_mods": mods}


def capture_exit(data):
    lines = data.decode("utf-8-sig", errors="replace").splitlines()
    match = re.fullmatch(r"capture-end exit=(-?\d+)", lines[-1]) if lines else None
    return int(match.group(1)) if match else None


def session_stop(path, exit_code):
    """(id, kind, detail) of the stop that ended a capture's session, from the boot report the
    same run wrote (`<work>/boot-report/boot_report.json` beside `<work>/performance/`), or
    None. A normal end (the window closed, the game returned) or a report older than the
    capture is no stop. The id groups equal stops: the kind, and the call target or the
    innermost guest function."""
    if not exit_code:
        return None
    report = path.parent.parent / "boot-report" / "boot_report.json"
    if not report.exists() or abs(report.stat().st_mtime - path.stat().st_mtime) > 120:
        return None
    data = json.loads(report.read_text(encoding="utf-8"))
    kind, detail = data.get("stop_kind", ""), data.get("stop_detail", "")
    if not kind or kind == "returned" or detail == "live window closed":
        return None
    target = re.search(r"to (\S+:0x[0-9A-F]+)", detail) if kind == "unregistered call target" else None
    last = data.get("last_function") or {}
    where = target.group(1) if target else f"{last.get('module', '?')}:{last.get('offset', '?')}"
    return "native-stop-" + re.sub(r"[^a-z0-9]+", "-", f"{kind}-{where}".lower()).strip("-"), kind, f"{detail} (in {where})"


def stop_issue(stop, at):
    sid, kind, detail = stop
    bug = dict(schema_version=1, id=sid, title=f"Session stopped: {kind}", category="stability",
               severity="unrated", description=f"The native runtime stopped the game: {detail}.",
               expected="The session continues until the player closes the window.",
               actual=f"{kind}: {detail}", reproduction=["Replay the captured session with the same build, profile and mods."],
               status="open", history=[dict(status="open", at=at, note="Grouped by stop kind and location.")])
    case = dict(schema_version=1, id=sid, title=bug["title"], bug_ids=[sid], prerequisites=[], configuration={},
                instructions=bug["reproduction"], required_evidence=["native-performance"],
                acceptance_criteria=["The same session passes the stop point."], required_verification=["automated"])
    return bug, case


def ingest_capture(registry, path, digest, header, settings, slow, stop=None):
    from bug_lab.service import now

    fingerprint = header["boot_sha256"]
    at = now()
    build_id = "native-" + fingerprint
    build = dict(schema_version=1, id=build_id, executable="eonrs-boot.exe", executable_sha256=fingerprint,
                 dependency_revision="unrecorded", patches={}, game_version=header["title"],
                 configuration={}, notes="SHA-256 recorded by the Launcher before boot.")
    run = dict(schema_version=1, id=digest, case_id=stop[0] if stop else SLOW_CASE if slow else None, build_id=build_id,
               configuration=settings, selected_attempt=None, created_at=at)
    attempt = dict(schema_version=1, id=digest, run_id=digest, status="incomplete",
                   reason="Opt-in capture awaiting review", created_at=at)
    evidence = dict(schema_version=1, id=digest, attempt_id=digest, kind="native-performance",
                    path=str(path.resolve()), sha256=digest, description="Launcher performance capture")
    issue = None
    if slow:
        bug = dict(schema_version=1, id=SLOW_CASE, title="Sustained guest slowdown", category="performance",
                   severity="unrated", description="Timing symptom seen in the native opening replay.",
                   expected="Guest playback meets the VBlank budget.",
                   actual="Two consecutive 60-VBlank windows each average at least 20 ms after startup.",
                   reproduction=["Run the documented warm-cache opening performance replay."], status="open",
                   history=[dict(status="open", at=at, note="Grouped by the measured timing symptom.")])
        case = dict(schema_version=1, id=SLOW_CASE, title=bug["title"], bug_ids=[SLOW_CASE], prerequisites=[],
                    configuration={}, instructions=bug["reproduction"], required_evidence=["native-performance"],
                    acceptance_criteria=["Compare the same scene on the same host and build configuration."],
                    required_verification=["automated"])
        issue = (bug, case)
    if stop:
        issue = stop_issue(stop, at)
    return registry.ingest_capture(build, run, attempt, evidence, issue)


def ingest_completed_capture(args):
    from bug_lab.service import BugLab

    path = pathlib.Path(args.capture)
    data = path.read_bytes()
    header, presents, _, slow, finished = parse_capture(data)
    settings = capture_configuration(header) if header else None
    if not (finished and presents and settings is not None):
        return
    with BugLab(args.registry) as store:
        ingest_capture(store, path, sha256_bytes(data), header, settings, slow, session_stop(path, capture_exit(data)))


def export_captures(args):
    source = pathlib.Path(args.captures)
    out = Staging(args.target, "captures")
    rows = []
    seen = set()
    added = 0
    registry = nullcontext()
    if args.registry:
        from bug_lab.service import BugLab
        registry = BugLab(args.registry)
    with registry as store:
        for path in sorted(source.glob("capture-*.txt")):
            data = path.read_bytes()
            digest = sha256_bytes(data)
            header, presents, profiles, slow, finished = parse_capture(data)
            if digest in seen or not header or (header["format"] == "eonrs-perf v2" and not finished):
                continue
            seen.add(digest)
            if store and finished and presents and (settings := capture_configuration(header)) is not None:
                added += ingest_capture(store, path, digest, header, settings, slow)
            text, header, intervals = capture_note(path, digest, header, presents, profiles, slow)
            out.write(f"reports/{path.stem}.md", text)
            median = f"{statistics.median(intervals) / 1000:.2f}" if intervals else "n/a"
            rows.append(f"| [[{path.stem}]] | {cell(header.get('gpu'))} | {cell(header.get('mute'))} | "
                        f"{cell(header.get('layout'))} | {cell(header.get('mods'))} | {median} |")
    index = [frontmatter({"source": "launcher-capture", "generated": True, "tags": ["eonrs/index"]}),
             "# Gameplay reports", "> [!info] Generated view\n> Regenerated from Launcher performance captures.\n",
             "| Report | GPU | Muted | Layout | Mods | Median present (ms) |", "| --- | --- | --- | --- | --- | ---: |"]
    out.write("Gameplay reports.md", "\n".join(index + rows) + "\n")
    out.commit({"captures": len(rows)})
    if args.registry:
        print(f"New registry evidence: {added}")


# ----------------------------------------------------------------- main

def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    sub = parser.add_subparsers(dest="command", required=True)
    b = sub.add_parser("bug-lab", help="Bug Lab registry view")
    b.add_argument("registry")
    b.add_argument("target")
    b.add_argument("--evidence-index", help="archive evidence-index.csv; links evidence to archived copies")
    b.add_argument("--origin", default="")
    b.set_defaults(run=export_bug_lab)
    k = sub.add_parser("knowledge", help="repository documents and Game Knowledge records")
    k.add_argument("target")
    k.add_argument("--doc", action="append", default=[], required=True)
    k.add_argument("--records", help="records.json or the folder that holds it")
    k.add_argument("--origin", default="", help="label for document notes")
    k.add_argument("--records-origin", default="", help="label for record notes")
    k.set_defaults(run=export_knowledge)
    c = sub.add_parser("captures", help="Launcher performance captures as gameplay reports")
    c.add_argument("captures")
    c.add_argument("target")
    c.add_argument("--registry", help="Ingest identified, completed captures into a local Bug Lab registry")
    c.set_defaults(run=export_captures)
    intake = sub.add_parser("ingest-capture", help="Ingest one completed Launcher capture")
    intake.add_argument("capture")
    intake.add_argument("registry")
    intake.set_defaults(run=ingest_completed_capture)
    args = parser.parse_args()
    args.run(args)


if __name__ == "__main__":
    main()
