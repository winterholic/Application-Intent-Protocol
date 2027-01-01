import copy
import hashlib
import json
import unittest
from acceptance import compare
from reference import reference
from test_reference import op, topic, reply


def encode(value):
    return json.dumps(value).encode()


class ComparatorTests(unittest.TestCase):
    def setUp(self):
        operations = [topic(), reply('first', 'x'), op('resolve', 'resolve', topic_id='t', resolution='accepted'),
                      op('archive', 'archive', topic_id='t'), op('rename', 'rename', author_id='b', label='Birch'),
                      op('read', 'read_topic', topic_id='t')]
        self.expected = reference({'schema_version': 1, 'cases': [{'case_id': 'draft', 'phase': 'change2', 'operations': operations}]})
        self.actual = {'schema_version': 1, 'cases': [copy.deepcopy(self.expected['cases'][1])]}
        self.raw = encode(self.expected)
        self.pin = hashlib.sha256(self.raw).hexdigest()

    def check(self, actual):
        return compare(self.raw, encode(actual), self.pin, 'change2', 'integration')

    def test_exact_match_and_pin(self):
        result = self.check(self.actual)
        self.assertTrue(result['passed'])
        self.assertEqual(result['matched_observations'], 6)
        with self.assertRaises(ValueError):
            compare(self.raw, encode(self.actual), '0' * 64, 'change2', 'integration')

    def test_missing_or_extra_observations_keep_denominator(self):
        self.actual['cases'][0]['observations'].pop()
        result = self.check(self.actual)
        self.assertFalse(result['passed'])
        self.assertEqual((result['matched_observations'], result['expected_observations']), (5, 6))
        self.assertFalse(self.check({'schema_version': 1, 'cases': []})['passed'])
        extra = copy.deepcopy(self.expected)
        self.assertFalse(self.check(extra)['passed'])

    def test_valid_shape_wrong_label_or_reference_is_rejected(self):
        for key, wrong in [('author_label', 'Old'), ('author_id', 'wrong')]:
            actual = copy.deepcopy(self.actual)
            actual['cases'][0]['observations'][-1]['topic']['replies'][0][key] = wrong
            result = self.check(actual)
            self.assertFalse(result['passed'])
            self.assertEqual(result['matched_observations'], 5)
            self.assertEqual(result['mismatches'][0]['fields'], ['topic'])

    def test_malformed_order_status_and_duplicate_json_fail(self):
        actual = copy.deepcopy(self.actual)
        actual['cases'][0]['observations'][-1]['topic']['replies'][0]['order'] = True
        self.assertEqual(self.check(actual)['mismatches'], [{'kind': 'malformed_actual'}])
        actual = copy.deepcopy(self.actual)
        actual['cases'][0]['observations'][0]['http_status'] = 200
        self.assertFalse(self.check(actual)['passed'])
        result = compare(self.raw, b'{"schema_version":1,"schema_version":1,"cases":[]}', self.pin, 'change2', 'integration')
        self.assertEqual(result['expected_observations'], 6)
        self.assertFalse(result['passed'])


if __name__ == '__main__':
    unittest.main()
