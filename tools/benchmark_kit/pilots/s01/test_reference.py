import unittest
from reference import reference


def op(rid, kind, **fields):
    return dict(request_id=rid, kind=kind, **fields)


def topic(rid='create', key='t'):
    return op(rid, 'create_topic', topic_id=key, author_id='a', label='Ash', title='Tools')


def reply(rid, key, author='b', label='Bee', topic_id='t'):
    return op(rid, 'post_reply', topic_id=topic_id, reply_id=key, author_id=author, label=label, body='Offer')


def trace(phase, operations):
    pack = {'schema_version': 1, 'cases': [{'case_id': 'case', 'phase': phase, 'operations': operations}]}
    native, integration = [row['observations'] for row in reference(pack)['cases']]
    assert [{**row, 'http_status': None} for row in integration] == native
    return {row['request_id']: row for row in integration}


class ReferenceTests(unittest.TestCase):
    def test_order_and_replay(self):
        rows = trace('initial', [topic(), reply('first', 'z'), reply('second', 'a'), reply('replay', 'z'),
                                 op('resolve', 'resolve', topic_id='t', resolution='accepted'), reply('closed', 'third'),
                                 op('read', 'read_topic', topic_id='t')])
        self.assertEqual(rows['replay']['code'], 'REPLAYED')
        self.assertEqual(rows['closed']['http_status'], 409)
        self.assertEqual(rows['read']['topic']['state'], 'RESOLVED')
        self.assertEqual([(r['reply_id'], r['order']) for r in rows['read']['topic']['replies']], [('z', 1), ('a', 2)])
        self.assertEqual(rows['create']['topic']['replies'], [])
        self.assertEqual(rows['first']['http_status'], 201)

    def test_archive_requires_resolution_and_preserves_history(self):
        archive = lambda rid, key='t': op(rid, 'archive', topic_id=key)
        rows = trace('change1', [topic(), topic('other', 'other'), archive('premature'), reply('first', 'x'),
                                 op('resolve', 'resolve', topic_id='t', resolution='accepted'), archive('archive'),
                                 archive('replay'), op('list', 'list_archived'), op('read', 'read_topic', topic_id='t')])
        self.assertEqual(rows['premature']['code'], 'CONFLICT')
        self.assertEqual(rows['list']['archived_ids'], ['t'])
        self.assertEqual(rows['archive']['topic']['replies'], rows['first']['topic']['replies'])
        self.assertEqual(rows['replay']['topic'], rows['read']['topic'])
        self.assertEqual(rows['read']['topic']['state'], 'ARCHIVED')

    def test_rename_projects_current_label_without_rewriting_history(self):
        rows = trace('change2', [topic(), reply('first', 'x'), reply('second', 'y', 'a', 'Ash'),
                                 op('resolve', 'resolve', topic_id='t', resolution='accepted'), op('archive', 'archive', topic_id='t'),
                                 op('rename', 'rename', author_id='b', label='Birch'), reply('replay', 'x'),
                                 reply('conflict', 'x', label='Birch'), op('read', 'read_topic', topic_id='t')])
        before, after = rows['archive']['topic'], rows['read']['topic']
        self.assertEqual(after['author_label'], 'Ash')
        self.assertEqual([r['author_label'] for r in before['replies']], ['Bee', 'Ash'])
        self.assertEqual([r['author_label'] for r in after['replies']], ['Birch', 'Ash'])
        self.assertEqual([{k: v for k, v in r.items() if k != 'author_label'} for r in before['replies']],
                         [{k: v for k, v in r.items() if k != 'author_label'} for r in after['replies']])
        self.assertEqual(after['state'], 'ARCHIVED')
        self.assertEqual(rows['replay']['topic'], after)
        self.assertEqual(rows['conflict']['code'], 'CONFLICT')

    def test_conflicts_no_mutation_and_phase_rules(self):
        rows = trace('initial', [topic(), reply('first', 'x'), topic('other', 'other'), reply('duplicate', 'x', topic_id='other'),
                                 reply('labelconflict', 'y', label='Wrong'), op('rename', 'rename', author_id='b', label='New'),
                                 op('archive', 'archive', topic_id='t'), op('read', 'read_topic', topic_id='t')])
        self.assertEqual([rows[k]['code'] for k in ('duplicate', 'labelconflict', 'rename', 'archive')],
                         ['CONFLICT', 'CONFLICT', 'UNSUPPORTED', 'UNSUPPORTED'])
        self.assertEqual(rows['read']['topic'], rows['first']['topic'])

    def test_malformed_and_duplicate_requests(self):
        for operations in ([topic(), topic()], [op('bad', 'read_topic', topic_id=123)], [op('bad', 'unknown')]):
            with self.assertRaises(ValueError):
                trace('initial', operations)


if __name__ == '__main__':
    unittest.main()
