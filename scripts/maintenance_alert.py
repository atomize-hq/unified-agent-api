#!/usr/bin/env python3
"""Keeps one open GitHub issue per maintenance automation that is failing.

A failing scheduled run is easy to miss, so a failure opens an issue (or comments on the one already
open) and the next healthy run closes it. Needs `gh`, GH_TOKEN with `issues: write`, and the
standard GITHUB_REPOSITORY and GITHUB_RUN_ID variables.
"""
import argparse
import json
import os
import subprocess

# The maintainer named in .github/CODEOWNERS; an assignee is always notified.
ASSIGNEE = 'Spenquatch'


def gh(*args):
    return subprocess.check_output(['gh', *args], text=True)


def open_issues(title):
    """The open issues this script filed under `title`; anyone may file one in a public repository."""
    # Not `gh issue list --app`: that asks GitHub's search, which left these issues out.
    listed = gh('api', '--paginate', '--jq', '.[] | {number, title}',
                f"repos/{os.environ['GITHUB_REPOSITORY']}/issues"
                '?state=open&creator=github-actions%5Bbot%5D&per_page=100')
    issues = map(json.loads, listed.splitlines())
    return [str(issue['number']) for issue in issues if issue['title'] == title]


def report(title, healthy, detail, run_url):
    issues = open_issues(title)
    if healthy:
        # Two runs failing at once can each open one.
        for issue in issues:
            gh('issue', 'close', issue, '--comment', f'Working again: {run_url}')
        return
    body = f'Failing run: {run_url}\n'
    if detail:
        # Upstream error text: indented so that nothing in it is read as Markdown or a mention.
        body += '\n' + ''.join(f'    {line}\n' for line in detail.splitlines())
    if issues:
        gh('issue', 'comment', issues[0], '--body', body)
    else:
        gh('issue', 'create', '--title', title, '--assignee', ASSIGNEE, '--body',
           body + '\nEach further failure adds a comment. The next healthy run closes this.\n')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--title', required=True)
    parser.add_argument('--healthy', required=True, choices=('true', 'false'))
    parser.add_argument('--detail', default='')
    args = parser.parse_args()
    env = os.environ
    report(args.title, args.healthy == 'true', args.detail,
           f"https://github.com/{env['GITHUB_REPOSITORY']}/actions/runs/{env['GITHUB_RUN_ID']}")


if __name__ == '__main__':
    main()
