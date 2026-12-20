#!/usr/bin/env bash
# A disposable household with synthetic data.
set -euo pipefail
cd "$(dirname "$0")"
mkdir -p .tmp && rm -rf .tmp/*
export DATABASE_URL="sqlite://$PWD/.tmp/e2e.sqlite?mode=rwc&journal_mode=wal&synchronous=normal&busy_timeout=5000&foreign_keys=on" \
  APP_URL=http://127.0.0.1:5162 MAIL_MAILER=log HANTERA_PUSH_CAPTURE=true \
  HANTERA_FIXED_NOW="${HANTERA_FIXED_NOW:-2026-12-11T10:00:00Z}"
export APP_KEY="base64:$(openssl rand -base64 32)" SESSION_SECURE_COOKIE=false
../target/debug/hantera migrate --force
../target/debug/hantera hantera:invite sam@example.org Sam > .tmp/sam.txt 2>&1
../target/debug/hantera hantera:invite alex@example.org Alex > .tmp/alex.txt 2>&1
sqlite3 .tmp/e2e.sqlite <seed.sql
for id in 1 2; do
  email=$(sqlite3 .tmp/e2e.sqlite "select email from users where id=$id")
  ../target/debug/hantera hantera:reset-link "$email" 2>&1 | grep -o "http[^ ]*" | tail -1 > ".tmp/link$id.txt"
  echo "$email" > ".tmp/email$id.txt"
done
cd .. && exec ./target/debug/hantera serve --host 127.0.0.1 --port 5162
