"""Checks what the maintenance alert asks GitHub to do; `gh` itself is replaced."""
import json
import unittest
from unittest import mock

import maintenance_alert as alert

TITLE = 'The nightly release watcher is failing'
RUN = 'https://github.com/owner/repo/actions/runs/7'


class AlertTests(unittest.TestCase):
    def report(self, healthy, issues=(), detail=''):
        calls = []

        def gh(*args):
            calls.append(args)
            return ''.join(json.dumps(i) + '\n' for i in issues) if args[0] == 'api' else ''

        with mock.patch.object(alert, 'gh', gh), \
                mock.patch.dict('os.environ', GITHUB_REPOSITORY='owner/repo'):
            alert.report(TITLE, healthy, detail, RUN)
        self.assertEqual(calls[0][:2], ('api', '--paginate'))
        self.assertIn('repos/owner/repo/issues?state=open&creator=github-actions%5Bbot%5D',
                      calls[0][-1])
        return calls[1:]

    def test_first_failure_opens_an_assigned_issue(self):
        (call,) = self.report(False, [{'number': 3, 'title': 'Something else'}])
        self.assertEqual(call[:4], ('issue', 'create', '--title', TITLE))
        self.assertEqual(call[call.index('--assignee') + 1], alert.ASSIGNEE)
        self.assertIn(RUN, call[-1])

    def test_later_failure_comments_on_the_open_issue(self):
        (call,) = self.report(False, [{'number': 9, 'title': TITLE}])
        self.assertEqual(call[:3], ('issue', 'comment', '9'))
        self.assertIn(RUN, call[-1])

    def test_recovery_closes_every_open_alert_and_health_is_silent(self):
        issues = [{'number': n, 'title': t} for n, t in ((9, TITLE), (8, 'Something else'), (7, TITLE))]
        calls = self.report(True, issues)
        self.assertEqual([call[:3] for call in calls],
                         [('issue', 'close', '9'), ('issue', 'close', '7')])
        self.assertEqual(self.report(True), [])

    def test_upstream_text_stays_inside_the_code_block(self):
        (call,) = self.report(False, detail='codex: 504\n```\n@someone [x](y)')
        for line in ('    codex: 504', '    ```', '    @someone [x](y)'):
            self.assertIn(line, call[-1].splitlines())


if __name__ == '__main__':
    unittest.main()
