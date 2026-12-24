#!/bin/sh
# CoXAgent pre-commit gate (SPEC Phase A4) — installed at onboarding.
# Engines run `git commit` themselves, so this hook is the one hard stop a
# forge-less project has. Deterministic only; a refusal names the line.
d=$(git diff --cached)
echo "$d" | grep -nE '^\+(<<<<<<<|=======$|>>>>>>>)' >/dev/null && {
  echo "pre-commit: committed conflict markers in the staged diff" >&2; exit 1; }
echo "$d" | grep -nE '^\+.*(BEGIN (RSA|OPENSSH|EC) PRIVATE KEY|password\s*=\s*.\w{12,}|(sk|ghp|gho|xox[bp])-[A-Za-z0-9_-]{20,}|AKIA[0-9A-Z]{16})' >/dev/null && {
  echo "pre-commit: staged diff looks like it carries a secret (key/token/password literal)" >&2; exit 1; }
exit 0
