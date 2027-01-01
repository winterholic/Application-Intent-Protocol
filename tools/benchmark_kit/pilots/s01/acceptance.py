"""Compare independently pinned S01 observation traces; no application execution."""
import argparse
import hashlib
import json
from pathlib import Path
from reference import MODES, PHASES, STATUS, exact, ident, require

FIELDS = ('request_id', 'code', 'topic', 'archived_ids', 'label', 'http_status')


def decode(raw):
    def pairs(items):
        result = {}
        for key, value in items:
            require(key not in result, 'duplicate JSON key')
            result[key] = value
        return result
    return json.loads(raw.decode('utf-8'), object_pairs_hook=pairs,
                      parse_constant=lambda _: require(False, 'invalid constant'))


def string(value):
    require(type(value) is str and bool(value.strip()), 'invalid text')


def topic(value):
    exact(value, ('topic_id', 'author_id', 'title', 'state', 'resolution', 'replies', 'author_label'))
    for key in ('topic_id', 'author_id'):
        ident(value[key])
    for key in ('title', 'author_label'):
        string(value[key])
    require(value['state'] in ('OPEN', 'RESOLVED', 'ARCHIVED'), 'invalid topic state')
    if value['state'] == 'OPEN':
        require(value['resolution'] is None, 'unexpected resolution')
    else:
        string(value['resolution'])
    require(type(value['replies']) is list, 'invalid replies')
    ids = set()
    for index, reply in enumerate(value['replies'], 1):
        exact(reply, ('reply_id', 'author_id', 'body', 'order', 'author_label'))
        ident(reply['reply_id'])
        ident(reply['author_id'])
        string(reply['body'])
        string(reply['author_label'])
        require(reply['reply_id'] not in ids and type(reply['order']) is int and reply['order'] == index, 'invalid reply order or identity')
        ids.add(reply['reply_id'])


def validate(pack):
    exact(pack, ('schema_version', 'cases'))
    require(type(pack['schema_version']) is int and pack['schema_version'] == 1 and type(pack['cases']) is list, 'invalid pack')
    cases = {}
    for case in pack['cases']:
        exact(case, ('case_id', 'phase', 'mode', 'observations'))
        ident(case['case_id'])
        phase, mode = case['phase'], case['mode']
        require(phase in PHASES and mode in MODES and type(case['observations']) is list, 'invalid case')
        key = (phase, mode, case['case_id'])
        require(key not in cases, 'duplicate case')
        seen = set()
        for row in case['observations']:
            exact(row, FIELDS)
            ident(row['request_id'])
            require(row['request_id'] not in seen, 'duplicate request')
            seen.add(row['request_id'])
            code = row['code']
            require(type(code) is str and code in STATUS, 'invalid code')
            require(row['http_status'] is None if mode == 'native' else type(row['http_status']) is int and row['http_status'] == STATUS[code], 'invalid expected status mapping')
            has_topic, has_label = row['topic'] is not None, row['label'] is not None
            if code in ('CREATED', 'REPLIED', 'RESOLVED', 'ARCHIVED', 'READ'):
                require(has_topic and not has_label, 'expected topic')
            elif code == 'RENAMED':
                require(has_label and not has_topic, 'expected label')
            elif code == 'REPLAYED':
                require(has_topic != has_label, 'invalid replay result')
            else:
                require(not has_topic and not has_label, 'unexpected payload')
            if has_topic:
                topic(row['topic'])
            if has_label:
                string(row['label'])
            if code == 'LISTED':
                require(type(row['archived_ids']) is list, 'invalid archived list')
                for item in row['archived_ids']:
                    ident(item)
                require(row['archived_ids'] == sorted(set(row['archived_ids'])), 'invalid archived ordering')
            else:
                require(row['archived_ids'] is None, 'unexpected archived list')
        cases[key] = case['observations']
    return cases


def compare(expected_bytes, actual_bytes, pin, phase, mode):
    require(phase in PHASES and mode in MODES, 'invalid phase or mode')
    require(hashlib.sha256(expected_bytes).hexdigest() == pin, 'expected pin mismatch')
    expected = {key: rows for key, rows in validate(decode(expected_bytes)).items() if key[:2] == (phase, mode)}
    require(expected and all(expected.values()), 'empty denominator')
    result = {'passed': False, 'expected_cases': len(expected), 'expected_observations': sum(map(len, expected.values())),
              'matched_cases': 0, 'matched_observations': 0, 'mismatches': []}
    try:
        actual = validate(decode(actual_bytes))
    except (ValueError, TypeError, KeyError, UnicodeError):
        result['mismatches'].append({'kind': 'malformed_actual'})
        return result
    for key, want in expected.items():
        if key not in actual:
            result['mismatches'].append({'kind': 'missing_case', 'case_id': key[2]})
            continue
        got = actual[key]
        if len(want) != len(got):
            result['mismatches'].append({'kind': 'observation_count', 'case_id': key[2]})
        matches = 0
        for index, (a, b) in enumerate(zip(want, got)):
            fields = [field for field in FIELDS if a[field] != b[field]]
            if fields:
                result['mismatches'].append({'kind': 'observation_mismatch', 'case_id': key[2], 'index': index, 'fields': fields})
            else:
                matches += 1
        result['matched_observations'] += matches
        result['matched_cases'] += int(matches == len(want) == len(got))
    for key in sorted(actual.keys() - expected.keys()):
        result['mismatches'].append({'kind': 'unexpected_case', 'case_id': key[2]})
    result['passed'] = not result['mismatches'] and result['matched_cases'] == result['expected_cases'] and result['matched_observations'] == result['expected_observations']
    return result


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--expected', type=Path, required=True)
    parser.add_argument('--expected-sha256', required=True)
    parser.add_argument('--actual', type=Path, required=True)
    parser.add_argument('--phase', choices=PHASES, required=True)
    parser.add_argument('--mode', choices=MODES, required=True)
    args = parser.parse_args()
    try:
        expected = args.expected.read_bytes()
        try:
            actual = args.actual.read_bytes()
        except OSError:
            actual = b''
        result = compare(expected, actual, args.expected_sha256, args.phase, args.mode)
    except (ValueError, TypeError, KeyError, UnicodeError, OSError):
        result = {'passed': False, 'kind': 'invalid_expected_or_pin'}
    print(json.dumps(result, indent=2))
    raise SystemExit(0 if result['passed'] else 1)
