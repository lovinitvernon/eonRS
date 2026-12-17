"""Persistent, UI-independent Bug Lab record and verification service."""
import hashlib
import json
import re
import sqlite3
import stat
from datetime import datetime, timezone
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
DEFAULT_STORE = ROOT / '.eonrs-buglab' / 'registry.sqlite3'
SCHEMAS = json.loads(Path(__file__).with_name('schemas.json').read_text(encoding='utf-8'))['$defs']
KINDS = ('bug', 'case', 'build', 'run', 'attempt', 'evidence', 'verification', 'session')
SESSION_TRANSITIONS = {
    'preparation': {'launching', 'failed', 'cancelled'},
    'launching': {'ready', 'incomplete', 'failed', 'cancelled'},
    'ready': {'running', 'evidence_collection', 'finalization', 'incomplete', 'failed', 'cancelled'},
    'running': {'evidence_collection', 'finalization', 'incomplete', 'failed', 'cancelled'},
    'evidence_collection': {'finalization', 'incomplete', 'failed', 'cancelled'},
    'finalization': {'complete', 'evidence_collection', 'incomplete', 'failed', 'cancelled'},
    'complete': set(), 'incomplete': set(), 'failed': set(), 'cancelled': set(),
}


class LabError(ValueError):
    pass


def now():
    return datetime.now(timezone.utc).isoformat()


def validate(kind, value):
    if kind not in KINDS:
        raise LabError(f'Unknown record kind: {kind}')

    def check(schema, item, location):
        if '$ref' in schema:
            return check(SCHEMAS[schema['$ref'].split('/')[-1]], item, location)
        if 'const' in schema and (type(item) is not type(schema['const']) or item != schema['const']):
            raise LabError(f'{location}: expected {schema["const"]!r}')
        if 'enum' in schema and item not in schema['enum']:
            raise LabError(f'{location}: invalid value {item!r}')
        types = schema.get('type')
        types = [types] if isinstance(types, str) else types
        if types:
            matches = {'object': lambda v: isinstance(v, dict), 'array': lambda v: isinstance(v, list),
                       'string': lambda v: isinstance(v, str), 'null': lambda v: v is None,
                       'integer': lambda v: type(v) is int}
            if not any(matches[t](item) for t in types):
                raise LabError(f'{location}: expected {" or ".join(types)}')
        if isinstance(item, str):
            if len(item) < schema.get('minLength', 0):
                raise LabError(f'{location}: empty string')
            if 'pattern' in schema and not re.fullmatch(schema['pattern'], item):
                raise LabError(f'{location}: invalid format')
        if type(item) is int and item < schema.get('minimum', item):
            raise LabError(f'{location}: below minimum')
        if isinstance(item, dict):
            for name in schema.get('required', []):
                if name not in item:
                    raise LabError(f'{location}: missing {name}')
            properties = schema.get('properties', {})
            if schema.get('additionalProperties') is False:
                extra = set(item) - set(properties)
                if extra:
                    raise LabError(f'{location}: unknown fields {sorted(extra)}')
            elif isinstance(schema.get('additionalProperties'), dict):
                for name in set(item) - set(properties):
                    check(schema['additionalProperties'], item[name], f'{location}.{name}')
            for name, child in properties.items():
                if name in item:
                    check(child, item[name], f'{location}.{name}')
        if isinstance(item, list):
            if len(item) < schema.get('minItems', 0):
                raise LabError(f'{location}: too few items')
            if schema.get('uniqueItems') and len({json.dumps(x, sort_keys=True) for x in item}) != len(item):
                raise LabError(f'{location}: duplicate items')
            if 'items' in schema:
                for index, child in enumerate(item):
                    check(schema['items'], child, f'{location}[{index}]')

    check(SCHEMAS[kind], value, kind)
    if kind == 'bug' and value['status'] != value['history'][-1]['status']:
        raise LabError('bug status must match its latest history event')
    if kind == 'case':
        for field in ('bug_ids', 'acceptance_criteria', 'required_evidence'):
            if not value[field]:
                raise LabError(f'case.{field}: at least one item is required')
    if kind == 'session' and value['action_index'] > len(value['instructions']):
        raise LabError('session.action_index exceeds the number of instructions')


def fingerprint(path):
    path = Path(path)
    if not path.is_file():
        raise LabError(f'Evidence file does not exist: {path}')
    with path.open('rb') as stream:
        return hashlib.file_digest(stream, 'sha256').hexdigest()


def fingerprint_evidence(path):
    """Hash a file or a directory tree, rejecting links and unsupported entries."""
    path = Path(path)
    try:
        path.lstat()
    except FileNotFoundError as error:
        raise LabError(f'Evidence does not exist: {path}') from error
    entries = []

    def visit(item):
        info = item.lstat()
        if item.is_symlink() or getattr(info, 'st_file_attributes', 0) & getattr(
                stat, 'FILE_ATTRIBUTE_REPARSE_POINT', 0):
            raise LabError(f'Evidence links are not supported: {item}')
        relative = item.relative_to(path).as_posix()
        if item.is_file():
            entries.append([relative, 'file', info.st_size, fingerprint(item)])
        elif item.is_dir():
            entries.append([relative, 'directory'])
            for child in sorted(item.iterdir(), key=lambda entry: entry.name):
                visit(child)
        else:
            raise LabError(f'Unsupported evidence entry: {item}')

    if path.is_file() and not path.is_symlink() and not (
            getattr(path.lstat(), 'st_file_attributes', 0) & getattr(stat, 'FILE_ATTRIBUTE_REPARSE_POINT', 0)):
        return fingerprint(path)
    visit(path)
    payload = json.dumps(entries, ensure_ascii=False, separators=(',', ':')).encode('utf-8')
    return hashlib.sha256(payload).hexdigest()


class BugLab:
    """Transactional local service. Callers own the connection and close it."""

    def __init__(self, path=DEFAULT_STORE, evidence_root=ROOT):
        self.path = Path(path)
        self.evidence_root = Path(evidence_root).resolve()
        self.path.parent.mkdir(parents=True, exist_ok=True)
        self.db = sqlite3.connect(self.path)
        self.db.execute('PRAGMA foreign_keys=ON')
        self.db.executescript('''
            CREATE TABLE IF NOT EXISTS metadata (key TEXT PRIMARY KEY, value TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS records (
                kind TEXT NOT NULL, id TEXT NOT NULL, data TEXT NOT NULL,
                PRIMARY KEY (kind, id));
            CREATE TABLE IF NOT EXISTS history (
                sequence INTEGER PRIMARY KEY AUTOINCREMENT, kind TEXT NOT NULL,
                id TEXT NOT NULL, at TEXT NOT NULL, data TEXT NOT NULL);
        ''')
        with self.db:
            self.db.execute("INSERT OR IGNORE INTO metadata VALUES ('schema_version', '1')")
            version = self.db.execute("SELECT value FROM metadata WHERE key='schema_version'").fetchone()[0]
            if version != '1':
                raise LabError(f'Unsupported registry version: {version}')

    @classmethod
    def open_read_only(cls, path=DEFAULT_STORE, evidence_root=ROOT):
        """Open an existing registry without creating, migrating, or writing it."""
        path = Path(path)
        if not path.is_file():
            raise LabError(f'Bug Lab registry not found: {path}')
        lab = cls.__new__(cls)
        lab.path = path
        lab.evidence_root = Path(evidence_root).resolve()
        lab.db = sqlite3.connect(path.resolve().as_uri() + '?mode=ro', uri=True)
        try:
            lab.db.execute('PRAGMA query_only = ON')
            row = lab.db.execute("SELECT value FROM metadata WHERE key='schema_version'").fetchone()
            if row is None or row[0] != '1':
                raise LabError(f'Unsupported registry version: {row[0] if row else "missing"}')
        except sqlite3.Error as error:
            lab.db.close()
            raise LabError(f'Bug Lab registry is unreadable: {error}') from error
        except LabError:
            lab.db.close()
            raise
        return lab

    def close(self):
        self.db.close()

    def __enter__(self):
        return self

    def __exit__(self, *args):
        self.close()

    def get(self, kind, identifier):
        row = self.db.execute('SELECT data FROM records WHERE kind=? AND id=?', (kind, identifier)).fetchone()
        if row is None:
            raise LabError(f'{kind} not found: {identifier}')
        record = json.loads(row[0])
        validate(kind, record)
        return record

    def list(self, kind):
        if kind not in KINDS:
            raise LabError(f'Unknown record kind: {kind}')
        return [self.get(kind, row[0]) for row in self.db.execute(
            'SELECT id FROM records WHERE kind=? ORDER BY id', (kind,))]

    def revisions(self, kind, identifier):
        self.get(kind, identifier)
        return [json.loads(row[0]) for row in self.db.execute(
            'SELECT data FROM history WHERE kind=? AND id=? ORDER BY sequence', (kind, identifier))]

    def _save(self, kind, record, create=False):
        validate(kind, record)
        data = json.dumps(record, sort_keys=True, ensure_ascii=False)
        try:
            if create:
                self.db.execute('INSERT INTO records VALUES (?, ?, ?)', (kind, record['id'], data))
            else:
                cursor = self.db.execute('UPDATE records SET data=? WHERE kind=? AND id=?',
                                         (data, kind, record['id']))
                if cursor.rowcount != 1:
                    raise LabError(f'{kind} not found: {record["id"]}')
            self.db.execute('INSERT INTO history (kind,id,at,data) VALUES (?,?,?,?)',
                            (kind, record['id'], now(), data))
        except sqlite3.IntegrityError as error:
            raise LabError(f'{kind} identifier already exists: {record["id"]}') from error

    def _relationships(self, kind, record):
        if kind == 'case':
            for identifier in record['bug_ids']:
                self.get('bug', identifier)
        elif kind == 'run':
            if record['case_id'] is not None:
                self.get('case', record['case_id'])
            self.get('build', record['build_id'])
            if record['selected_attempt'] is not None:
                attempt = self.get('attempt', record['selected_attempt'])
                if attempt['run_id'] != record['id'] or attempt['status'] != 'complete':
                    raise LabError('Selected attempt must be complete and belong to this run')
        elif kind == 'attempt':
            self.get('run', record['run_id'])
        elif kind == 'session':
            attempt = self.get('attempt', record['attempt_id'])
            if attempt['run_id'] != record['run_id']:
                raise LabError('Session attempt must belong to its run')
        elif kind in ('evidence', 'verification'):
            attempt = self.get('attempt', record['attempt_id'])
            if kind == 'verification':
                run = self.get('run', attempt['run_id'])
                case = self.get('case', run['case_id'])
                if attempt['status'] != 'complete' or not set(record['criteria']).issubset(case['acceptance_criteria']):
                    raise LabError('Verification requires a completed attempt and its case criteria')

    def create(self, kind, record):
        validate(kind, record)
        if kind in ('evidence', 'verification', 'session'):
            raise LabError(f'Use the dedicated {kind} operation')
        if kind == 'build':
            raise LabError('Use capture_build to fingerprint the executable and patches')
        if kind == 'bug' and (record['status'] != 'open' or len(record['history']) != 1):
            raise LabError('New bugs must start open with one history event')
        if kind == 'run' and record['selected_attempt'] is not None:
            raise LabError('New runs cannot select an attempt')
        if kind == 'attempt' and record['status'] != 'incomplete':
            raise LabError('New attempts must start incomplete')
        with self.db:
            self.db.execute('BEGIN IMMEDIATE')
            self._relationships(kind, record)
            self._save(kind, record, create=True)
        return record

    def ingest_capture(self, build, run, attempt, evidence, issue=None):
        """Record a Launcher capture and its launch-time build fingerprint atomically."""
        for kind, record in (('build', build), ('run', run), ('attempt', attempt), ('evidence', evidence)):
            validate(kind, record)
        evidence = dict(evidence, sha256=fingerprint_evidence(self.path_for(evidence)))
        if evidence['sha256'] != evidence['id']:
            raise LabError('Capture changed while it was being ingested')
        with self.db:
            self.db.execute('BEGIN IMMEDIATE')
            def exists(kind, record):
                return self.db.execute('SELECT 1 FROM records WHERE kind = ? AND id = ?',
                                       (kind, record['id'])).fetchone() is not None

            if exists('evidence', evidence):
                return False
            if issue is not None:
                bug, case = issue
                if not exists('bug', bug):
                    self._save('bug', bug, create=True)
                self._relationships('case', case)
                if not exists('case', case):
                    self._save('case', case, create=True)
            if not exists('build', build):
                self._save('build', build, create=True)
            self._relationships('run', run)
            self._save('run', run, create=True)
            self._relationships('attempt', attempt)
            self._save('attempt', attempt, create=True)
            self._relationships('evidence', evidence)
            self._save('evidence', evidence, create=True)
            return True

    def capture_build(self, record):
        """Create a build identity from the currently readable executable."""
        record = dict(record)
        path = Path(record['executable'])
        if not path.is_absolute():
            path = self.evidence_root / path
        record['executable_sha256'] = fingerprint(path)
        patches = {}
        for name in record['patches']:
            path = Path(name)
            patches[name] = fingerprint(path if path.is_absolute() else self.evidence_root / path)
        record['patches'] = patches
        validate('build', record)
        with self.db:
            self._save('build', record, create=True)
        return record

    def associate_case(self, case_id, bug_id):
        with self.db:
            self.db.execute('BEGIN IMMEDIATE')
            case = self.get('case', case_id)
            self.get('bug', bug_id)
            if bug_id not in case['bug_ids']:
                case['bug_ids'].append(bug_id)
                self._save('case', case)
        return case

    def create_session_bundle(self, run, attempt, session, new_run=True):
        """Create a session and its attempt, optionally with a new run, atomically."""
        for kind, record in (('attempt', attempt), ('session', session)):
            validate(kind, record)
        if attempt['status'] != 'incomplete' or session['state'] != 'preparation':
            raise LabError('Sessions and attempts must start in preparation and incomplete')
        with self.db:
            self.db.execute('BEGIN IMMEDIATE')
            if new_run:
                validate('run', run)
                if run['selected_attempt'] is not None:
                    raise LabError('New runs cannot select an attempt')
                self._relationships('run', run)
                self._save('run', run, create=True)
            elif self.get('run', run['id']) != run:
                raise LabError('Run changed before retry')
            self._relationships('attempt', attempt)
            self._save('attempt', attempt, create=True)
            self._relationships('session', session)
            self._save('session', session, create=True)
        return session

    def save_session(self, record, previous):
        """Persist a checked session transition without overwriting concurrent changes."""
        validate('session', record)
        with self.db:
            self.db.execute('BEGIN IMMEDIATE')
            current = self.get('session', record['id'])
            if current != previous:
                raise LabError('Session changed concurrently; inspect and retry')
            for key in ('id', 'mode', 'run_id', 'attempt_id', 'configuration', 'instructions', 'created_at'):
                if current[key] != record[key]:
                    raise LabError(f'Session {key} cannot be changed')
            if record['state'] != current['state'] and record['state'] not in SESSION_TRANSITIONS[current['state']]:
                raise LabError(f'Invalid session transition: {current["state"]} -> {record["state"]}')
            if record['action_index'] < current['action_index'] or record['action_index'] > current['action_index'] + 1:
                raise LabError('Guided actions must advance in order')
            if current['process_state'] == 'exited' and record['process_state'] != 'exited':
                raise LabError('An exited process cannot become running')
            self._save('session', record)
        return record

    def link_exploratory_bug(self, session_id, bug, case):
        """Attach a newly reported bug and case without moving existing evidence."""
        validate('bug', bug)
        validate('case', case)
        if bug['status'] != 'open' or len(bug['history']) != 1 or case['bug_ids'] != [bug['id']]:
            raise LabError('Exploratory bug must start open and its case must reference it')
        with self.db:
            self.db.execute('BEGIN IMMEDIATE')
            session = self.get('session', session_id)
            run = self.get('run', session['run_id'])
            if session['mode'] != 'exploratory' or run['case_id'] is not None:
                raise LabError('Session is not an unassociated exploratory run')
            self._save('bug', bug, create=True)
            self._relationships('case', case)
            self._save('case', case, create=True)
            run['case_id'] = case['id']
            self._save('run', run)
        return bug

    def path_for(self, evidence):
        path = Path(evidence['path'])
        return path if path.is_absolute() else self.evidence_root / path

    def inspect_evidence(self, evidence):
        path = self.path_for(evidence)
        try:
            path.lstat()
        except FileNotFoundError:
            return 'missing'
        if evidence['sha256'] is None:
            return 'unfingerprinted'
        return 'present' if fingerprint_evidence(path) == evidence['sha256'] else 'changed'

    def add_evidence(self, record):
        validate('evidence', record)
        record = dict(record, sha256=fingerprint_evidence(self.path_for(record)))
        with self.db:
            self.db.execute('BEGIN IMMEDIATE')
            attempt = self.get('attempt', record['attempt_id'])
            if attempt['status'] == 'complete':
                raise LabError('Evidence cannot be added to a completed attempt')
            self._save('evidence', record, create=True)
        return record

    def finish_attempt(self, identifier, status, reason):
        if status not in ('complete', 'failed') or not reason:
            raise LabError('Attempt completion requires complete/failed and a reason')
        with self.db:
            self.db.execute('BEGIN IMMEDIATE')
            attempt = self.get('attempt', identifier)
            if attempt['status'] != 'incomplete':
                raise LabError('Only incomplete attempts can be finished; create a retry instead')
            if status == 'complete':
                run = self.get('run', attempt['run_id'])
                sessions = [s for s in self.list('session') if s['attempt_id'] == identifier]
                if sessions and any(s['state'] != 'finalization' or s['process_state'] != 'exited'
                                    or s['action_index'] != len(s['instructions']) for s in sessions):
                    raise LabError('Session attempt requires finalized gameplay and completed instructions')
                case = self.get('case', run['case_id']) if run['case_id'] else None
                evidence = [e for e in self.list('evidence') if e['attempt_id'] == identifier]
                available = {e['kind'] for e in evidence if self.inspect_evidence(e) == 'present'}
                missing = set(case['required_evidence'] if case else ()) - available
                if missing:
                    raise LabError(f'Required evidence missing or changed: {sorted(missing)}')
            attempt.update(status=status, reason=reason)
            self._save('attempt', attempt)
        return attempt

    def select_attempt(self, run_id, attempt_id):
        with self.db:
            self.db.execute('BEGIN IMMEDIATE')
            run = self.get('run', run_id)
            attempt = self.get('attempt', attempt_id)
            if attempt['run_id'] != run_id or attempt['status'] != 'complete':
                raise LabError('Selected attempt must be complete and belong to this run')
            run['selected_attempt'] = attempt_id
            self._save('run', run)
        return run

    def add_verification(self, record):
        validate('verification', record)
        with self.db:
            self.db.execute('BEGIN IMMEDIATE')
            attempt = self.get('attempt', record['attempt_id'])
            if attempt['status'] != 'complete':
                raise LabError('Verification requires a completed attempt')
            sessions = [s for s in self.list('session') if s['attempt_id'] == attempt['id']]
            if any(s['state'] != 'complete' for s in sessions):
                raise LabError('Verification requires a completed gameplay session')
            run = self.get('run', attempt['run_id'])
            if run['case_id'] is None:
                raise LabError('Exploratory runs need a test case before verification')
            case = self.get('case', run['case_id'])
            if not set(record['criteria']).issubset(case['acceptance_criteria']):
                raise LabError('Verification criteria must belong to the test case')
            self._save('verification', record, create=True)
        return record

    def verification_status(self, run_id, check_files=True):
        run = self.get('run', run_id)
        if run['case_id'] is None:
            return False, ['Exploratory run has no test case']
        case = self.get('case', run['case_id'])
        if not run['selected_attempt']:
            return False, ['No completed attempt selected']
        attempt = self.get('attempt', run['selected_attempt'])
        if attempt['run_id'] != run_id or attempt['status'] != 'complete':
            return False, ['Selected attempt is not complete']
        sessions = [s for s in self.list('session') if s['attempt_id'] == attempt['id']]
        if any(s['state'] != 'complete' for s in sessions):
            return False, ['Gameplay session is not complete']
        evidence = [e for e in self.list('evidence') if e['attempt_id'] == attempt['id']]
        available = {e['kind'] for e in evidence if not check_files or self.inspect_evidence(e) == 'present'}
        problems = []
        for kind in case['required_evidence']:
            if kind not in available:
                states = sorted({self.inspect_evidence(e) for e in evidence if e['kind'] == kind})
                problems.append(f'Required evidence not verified: {kind} ({", ".join(states) if states else "not registered"})')
        outcomes = [v for v in self.list('verification') if v['attempt_id'] == attempt['id']]
        passed = [v for v in outcomes if v['outcome'] == 'passed']
        for kind in case['required_verification']:
            if not any(v['kind'] == kind for v in passed):
                problems.append(f'Missing passed {kind} verification')
        criteria = {criterion for v in passed for criterion in v['criteria']}
        problems.extend(f'Unverified criterion: {criterion}' for criterion in case['acceptance_criteria']
                        if criterion not in criteria)
        if any(v['outcome'] == 'failed' for v in outcomes):
            problems.append('Attempt contains a failed verification')
        return not problems, problems

    def set_status(self, bug_id, status, note):
        if status not in ('open', 'fixed', 'verified') or not note:
            raise LabError('Status and history note are required')
        with self.db:
            self.db.execute('BEGIN IMMEDIATE')
            bug = self.get('bug', bug_id)
            if status == 'verified':
                cases = [c for c in self.list('case') if bug_id in c['bug_ids']]
                runs = [r for r in self.list('run') if r['case_id'] in {c['id'] for c in cases}]
                if not any(self.verification_status(r['id'])[0] for r in runs):
                    raise LabError('Verified status requires a selected completed attempt with passing checks and present evidence')
            bug['status'] = status
            bug['history'].append({'status': status, 'at': now(), 'note': note})
            self._save('bug', bug)
        return bug

    def report(self, bug_id):
        bug = self.get('bug', bug_id)
        cases = [c for c in self.list('case') if bug_id in c['bug_ids']]
        runs = [r for r in self.list('run') if r['case_id'] in {c['id'] for c in cases}]
        attempts = [a for a in self.list('attempt') if a['run_id'] in {r['id'] for r in runs}]
        ids = {a['id'] for a in attempts}
        evidence = [dict(e, availability=self.inspect_evidence(e)) for e in self.list('evidence')
                    if e['attempt_id'] in ids]
        return {'bug': bug, 'cases': cases, 'runs': runs, 'attempts': attempts, 'evidence': evidence,
                'sessions': [s for s in self.list('session') if s['attempt_id'] in ids],
                'builds': [self.get('build', i) for i in sorted({r['build_id'] for r in runs})],
                'verifications': [v for v in self.list('verification') if v['attempt_id'] in ids],
                'current_run_checks': {r['id']: self.verification_status(r['id']) for r in runs}}

    def import_history(self, seed_id, records):
        """Import an explicitly historical bundle once, without re-verifying files."""
        with self.db:
            self.db.execute('BEGIN IMMEDIATE')
            if self.db.execute('SELECT 1 FROM metadata WHERE key=?', ('seed:' + seed_id,)).fetchone():
                return False
            for kind, record in records:
                validate(kind, record)
                self._save(kind, record, create=True)
            for kind, record in records:
                self._relationships(kind, record)
            for kind, record in records:
                if kind == 'bug' and record['status'] == 'verified':
                    cases = [c for c in self.list('case') if record['id'] in c['bug_ids']]
                    runs = [r for r in self.list('run') if r['case_id'] in {c['id'] for c in cases}]
                    if not any(self.verification_status(r['id'], check_files=False)[0] for r in runs):
                        raise LabError('Historical verified bug lacks a complete documented verification')
            self.db.execute('INSERT INTO metadata VALUES (?, ?)', ('seed:' + seed_id, now()))
        return True
