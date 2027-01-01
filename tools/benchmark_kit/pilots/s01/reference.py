"""Public S01 discussion reference, not an AIP implementation or sealed oracle."""
import argparse
import copy
import json
from pathlib import Path
import re

PHASES = ('initial', 'change1', 'change2')
MODES = ('native', 'integration')
FIELDS = {
    'create_topic': ('topic_id', 'author_id', 'label', 'title'),
    'post_reply': ('topic_id', 'reply_id', 'author_id', 'label', 'body'),
    'resolve': ('topic_id', 'resolution'),
    'archive': ('topic_id',),
    'rename': ('author_id', 'label'),
    'read_topic': ('topic_id',),
    'list_archived': (),
}
STATUS = {'CREATED': 201, 'REPLIED': 201, 'RESOLVED': 200, 'ARCHIVED': 200,
          'RENAMED': 200, 'READ': 200, 'LISTED': 200, 'REPLAYED': 200,
          'NOT_FOUND': 404, 'CONFLICT': 409, 'UNSUPPORTED': 405}


def require(ok, reason):
    if not ok:
        raise ValueError(reason)


def exact(row, fields):
    require(type(row) is dict and set(row) == set(fields), 'invalid fields')


def ident(value):
    require(type(value) is str and re.fullmatch(r'[A-Za-z0-9_-]+', value), 'invalid identifier')


def read_json(path):
    def pairs(items):
        result = {}
        for key, value in items:
            require(key not in result, 'duplicate JSON key')
            result[key] = value
        return result
    return json.loads(Path(path).read_text(encoding='utf-8'), object_pairs_hook=pairs,
                      parse_constant=lambda _: require(False, 'invalid constant'))


class Discussion:
    def __init__(self, phase):
        require(phase in PHASES, 'invalid phase')
        self.phase = phase
        self.topics = {}
        self.labels = {}
        self.replies = {}
        self.created_topics = {}

    def view(self, topic_id):
        topic = copy.deepcopy(self.topics[topic_id])
        topic['author_label'] = self.labels[topic['author_id']]
        for reply in topic['replies']:
            reply['author_label'] = self.labels[reply['author_id']]
        return topic

    def command(self, op, mode):
        kind = op.get('kind')
        require(kind in FIELDS, 'invalid action')
        exact(op, ('request_id', 'kind', *FIELDS[kind]))
        for key in ('request_id', *FIELDS[kind]):
            if key.endswith('_id'):
                ident(op[key])
            else:
                require(type(op[key]) is str and bool(op[key].strip()), 'invalid text')
        def out(code, topic=None, archived=None, label=None):
            return {'request_id': op['request_id'], 'code': code, 'topic': topic,
                    'archived_ids': archived, 'label': label,
                    'http_status': STATUS[code] if mode == 'integration' else None}
        if (kind in ('archive', 'list_archived') and self.phase == 'initial'
                or kind == 'rename' and self.phase != 'change2'):
            return out('UNSUPPORTED')
        key = op.get('topic_id')
        author = op.get('author_id')
        label = op.get('label')
        if kind == 'list_archived':
            return out('LISTED', archived=sorted(k for k, t in self.topics.items() if t['state'] == 'ARCHIVED'))
        if kind == 'rename':
            if author not in self.labels:
                return out('NOT_FOUND')
            if self.labels[author] == label:
                return out('REPLAYED', label=label)
            self.labels[author] = label
            return out('RENAMED', label=label)
        if kind == 'create_topic':
            if key in self.topics:
                if self.created_topics[key] == (author, label, op['title']):
                    return out('REPLAYED', self.view(key))
                return out('CONFLICT')
            if author in self.labels and self.labels[author] != label:
                return out('CONFLICT')
            self.labels.setdefault(author, label)
            self.created_topics[key] = (author, label, op['title'])
            self.topics[key] = {'topic_id': key, 'author_id': author, 'title': op['title'],
                                'state': 'OPEN', 'resolution': None, 'replies': []}
            return out('CREATED', self.view(key))
        if key not in self.topics:
            return out('NOT_FOUND')
        topic = self.topics[key]
        if kind == 'read_topic':
            return out('READ', self.view(key))
        if kind == 'post_reply':
            reply_id = op['reply_id']
            payload = (key, author, label, op['body'])
            if reply_id in self.replies:
                if self.replies[reply_id] == payload:
                    return out('REPLAYED', self.view(key))
                return out('CONFLICT')
            if topic['state'] != 'OPEN' or author in self.labels and self.labels[author] != label:
                return out('CONFLICT')
            self.labels.setdefault(author, label)
            self.replies[reply_id] = payload
            topic['replies'].append({'reply_id': reply_id, 'author_id': author,
                                     'body': op['body'], 'order': len(topic['replies']) + 1})
            return out('REPLIED', self.view(key))
        if kind == 'resolve':
            if topic['resolution'] == op['resolution']:
                return out('REPLAYED', self.view(key))
            if topic['state'] != 'OPEN':
                return out('CONFLICT')
            topic['state'], topic['resolution'] = 'RESOLVED', op['resolution']
            return out('RESOLVED', self.view(key))
        if kind == 'archive':
            if topic['state'] == 'ARCHIVED':
                return out('REPLAYED', self.view(key))
            if topic['state'] != 'RESOLVED':
                return out('CONFLICT')
            topic['state'] = 'ARCHIVED'
            return out('ARCHIVED', self.view(key))
        raise AssertionError('unreachable')


def reference(pack, modes=MODES):
    exact(pack, ('schema_version', 'cases'))
    require(type(pack['schema_version']) is int and pack['schema_version'] == 1 and type(pack['cases']) is list, 'invalid pack')
    require(bool(modes) and len(set(modes)) == len(modes) and all(m in MODES for m in modes), 'invalid modes')
    result, seen = [], set()
    for case in pack['cases']:
        exact(case, ('case_id', 'phase', 'operations'))
        ident(case['case_id'])
        key = (case['phase'], case['case_id'])
        require(key not in seen and type(case['operations']) is list and bool(case['operations']), 'duplicate or empty case')
        seen.add(key)
        ids = [op['request_id'] for op in case['operations']]
        require(len(ids) == len(set(ids)), 'duplicate request')
        for mode in modes:
            app = Discussion(case['phase'])
            result.append({'case_id': case['case_id'], 'phase': case['phase'], 'mode': mode,
                           'observations': [app.command(op, mode) for op in case['operations']]})
    return {'schema_version': 1, 'cases': result}


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--input', required=True)
    parser.add_argument('--mode', choices=(*MODES, 'both'), default='both')
    args = parser.parse_args()
    print(json.dumps(reference(read_json(args.input), MODES if args.mode == 'both' else (args.mode,)), indent=2))
