#!/usr/bin/env python3
"""Import the archived AMX native handler bindings into the Game Knowledge records.

    python scripts/import_amx_natives.py --evidence <bytecode-archive>/evidence [--decomp ../oras-decomp]

Reads Cycle 10's `cycle10-registration/conditional-native-bindings.json` (the AMX native
names the field registrar installs, each with its DllField handler) and joins every handler
with oras-decomp's function table and ledger (`config/as-v1.4/functions.csv`,
`matched.csv`; DllField rows are file offsets, the archive's coordinates). Writes
`config/as-v1.4/knowledge/records/amx_natives.json`: one `function` record per handler,
`MAPPED` (a verified registrar path whose install stays conditional) or `CONFLICTING` (two
handlers for one hash, kept apart as Cycle 10 does). A handler that is not a table start
stops the import: the join is the check. Names and addresses only; no game bytes.

Cycle 11's per-call-site witnesses (`cycle11-structure/extended-cross-layer-key-witnesses.jsonl`:
script unit and instruction offset, native identity, wrapper, engine call) are joined too: a
witness whose wrapper is not the handler its identity's record names, or whose engine call
target is not a code.bin function start, stops the import. Each record with witnesses gets
their count and its engine functions.
"""
import argparse
import csv
import hashlib
import json
import re
from pathlib import Path

REPO = Path(__file__).resolve().parents[1]
SOURCE = "cycle10-registration/conditional-native-bindings.json"
WITNESSES = "cycle11-structure/extended-cross-layer-key-witnesses.jsonl"
OUT = REPO / "config/as-v1.4/knowledge/records/amx_natives.json"


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--evidence", type=Path, required=True, help="the bytecode archive's evidence folder")
    ap.add_argument("--decomp", type=Path, default=REPO.parent / "oras-decomp")
    ap.add_argument("--out", type=Path, default=OUT)
    a = ap.parse_args()

    raw = (a.evidence / SOURCE).read_bytes()
    bindings = json.loads(raw)
    evidence_sha = hashlib.sha256(raw).hexdigest()
    table_path = a.decomp / "config/as-v1.4/functions.csv"
    table = {int(r[1], 16): r for r in csv.reader(table_path.open(encoding="utf-8")) if r and r[0] == "DllField"}
    matched = {}
    for r in csv.reader((a.decomp / "config/as-v1.4/matched.csv").open(encoding="utf-8")):
        m = re.fullmatch(r"DllField:0x([0-9A-F]{8})", r[0]) if r else None
        if m:
            matched[int(m.group(1), 16)] = r[1]

    code = {int(r[1], 16): r for r in csv.reader(table_path.open(encoding="utf-8")) if r and r[0] == "code.bin"}
    wraw = (a.evidence / WITNESSES).read_bytes()
    wsha = hashlib.sha256(wraw).hexdigest()
    handlers = {}
    for b in bindings:
        handlers.setdefault(b["hash_identity"], set()).add(b["handler_file_offset"])
    sites = {}
    for line in wraw.decode("utf-8").splitlines():
        w = json.loads(line)
        if w["wrapper"] not in handlers.get(w["identity"], ()):
            raise SystemExit(f"witness {w['unit']}+{w['offset']}: wrapper 0x{w['wrapper']:X} is not a handler of {w['identity']}")
        if w["engine"] not in code:
            raise SystemExit(f"witness {w['unit']}+{w['offset']}: engine 0x{w['engine']:08X} is not a code.bin function start")
        n, units, engines = sites.get(w["wrapper"], (0, set(), set()))
        sites[w["wrapper"]] = (n + 1, units | {w["unit"]}, engines | {w["engine"]})

    records, seen = [], set()
    for b in sorted(bindings, key=lambda b: (b["name"], b["handler_file_offset"])):
        off = b["handler_file_offset"]
        if b["module"] != "DllField" or off not in table:
            raise SystemExit(f"{b['name']}: handler {b['module']}:0x{off:08X} is not a function start of {table_path}")
        row = table[off]
        symbol = matched.get(off) or row[6] or f"f_DllField_{off:08X}"
        conflicting = b["status"] == "conflicting_handlers_keep_separate"
        rid = f"function.amx-native.{re.sub(r'[^a-z0-9]+', '-', b['name'].lower()).strip('-')}-{off:06x}"
        if rid in seen:
            raise SystemExit(f"duplicate record id {rid}")
        seen.add(rid)
        installs = ", ".join(f"0x{p:08X}" for p in b["install_paths"])
        records.append({
            "schema_version": 1,
            "id": rid,
            "kind": "function",
            "name": f"AMX native {b['name']} handler",
            "game": "ALPHA_SAPPHIRE",
            "version": "1.4",
            "status": "CONFLICTING" if conflicting else "MAPPED",
            "summary": (f"DllField handler the {b['owning_context']} installs for the AMX native "
                        f"{b['name']} ({b['hash_identity']}), registration table 0x{b['table']:X}, "
                        f"slot 0x{b['slot']:X}, install path(s) {installs}."
                        + (" Another handler has the same hash; Cycle 10 keeps both apart." if conflicting else "")),
            "uncertainty": "Static only. The install holds when: " + "; ".join(b["remaining_conditions"]) + ".",
            "original_name": b["name"],
            "address": {"space": "module_relative", "value": off, "module": "DllField"},
            "signature": None,
            "calling_convention": None,
            "mapping": {"symbol": symbol, "archive_sha256": b["module_sha256"]},
            "size": int(row[3]),
            "provenance": [{
                "repository": "private bytecode research archive (docs/research/bytecode-archive)",
                "revision": evidence_sha,
                "path": f"evidence/{SOURCE}",
                "location": f"index {b['index']}",
                "license": "private research notes; names and addresses only",
            }],
            "verification_evidence": [
                {"kind": "static_registrar_path", "reference": f"evidence/{SOURCE}",
                 "description": f"Cycle 10: {b['status']}; {b['same_hash_rows']} row(s) with this hash.",
                 "sha256": evidence_sha},
                {"kind": "static_cross_check", "reference": "oras-decomp config/as-v1.4/functions.csv",
                 "description": f"The handler offset is a DllField function start ({row[3]} bytes)"
                                + (f", matched as {matched[off]}" if off in matched else "") + "."},
            ] + ([{
                "kind": "static_callsite_witnesses", "reference": f"evidence/{WITNESSES}",
                "description": (f"Cycle 11: {sites[off][0]} script call sites in {len(sites[off][1])} unit(s) reach this "
                                f"handler under its hash, each through the engine function(s) "
                                + ", ".join(f"code.bin 0x{e:08X}" for e in sorted(sites[off][2]))
                                + " (function-table starts). Their key meaning is unverified."),
                "sha256": wsha}] if off in sites else []),
        })
    a.out.write_text(json.dumps({"schema_version": 1, "records": records}, indent=1) + "\n", encoding="utf-8", newline="\n")
    statuses = {s: sum(r["status"] == s for r in records) for s in ("MAPPED", "CONFLICTING")}
    print(f"{a.out.relative_to(REPO).as_posix()}: {len(records)} records {statuses}; "
          f"{sum(1 for r in records if r['address']['value'] in matched)} handlers already matched in oras-decomp; "
          f"{sum(v[0] for v in sites.values())} call-site witnesses on {len(sites)} handlers")


if __name__ == "__main__":
    main()
