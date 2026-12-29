# Hantera

A shared planner for the people you live with. See who's walked the dog, what needs doing this week and what's left to pick up at the market.

<p>
  <img src="docs/today.png" width="320" alt="Today in the order it happens: an overdue bill, water to drink, vitamins at 17:00 and things to count">
  <img src="docs/market.png" width="320" alt="Shared shopping list with five items to pick up">
</p>

Add something and say how often: once, every day (twice for teeth, eight times for water), on certain days, every few days counted from the last time, or just count it when it happens. A line under the form says exactly what Hantera will do with it. Today then reads in the order of your day, and reminders arrive one at a time, spread over the day, about whatever matters most right now. Set a time and it's kept.

Share a shopping list and mark things you couldn't find. The history view keeps track of completed work and points. Each person has their own time zone. The day rolls over at 6 am by default.

Hantera is an invite-only web app for one household. It runs on [Laravel for Rust](https://crates.io/crates/laravel-rust), SQLite, MiniJinja and htmx. One process serves pages and another schedules reminders. Both use the same local database.

## Start with Docker Compose

You'll need Docker with Compose v2, OpenSSL and a shell. The first build compiles Rust from source. Run these commands once in a fresh checkout.

```sh
git clone https://github.com/dotMavriQ/Hantera.git
cd Hantera
umask 077
sed "s|^APP_KEY=.*|APP_KEY=base64:$(openssl rand -base64 32)|" .env.example > .env
docker compose up -d --build --wait
```

Open [localhost:5150](http://localhost:5150). If you're moving from Hantera 1, **import before creating any accounts**. Otherwise invite yourself, replacing the example address and name.

```sh
docker compose exec web hantera hantera:invite sam@example.org Sam
```

Open the printed link to set your password. Repeat for each person and send them their link privately. Invitations work once and expire after seven days. To issue a one-hour password reset link, run `docker compose exec web hantera hantera:reset-link sam@example.org`.

## Use it on your phones

The default server listens on the host's loopback interface. Put an HTTPS reverse proxy in front of port 5150 and set these values in `.env` before inviting people on other devices.

- Set `APP_URL` to the public HTTPS address and `SESSION_SECURE_COOKIE=true`.
- Set `HANTERA_VAPID_SUBJECT` to a contact URI such as `mailto:admin@example.org`. Each device needs to allow notifications.
- Set `TZ` for the containers and check each person's time zone in Settings. Adjust `HANTERA_ROLLOVER_HOUR` for late nights.
- By default mail goes to logs. Keep logs private. For delivery set `MAIL_MAILER=resend`, `RESEND_API_KEY` and a verified `MAIL_FROM_ADDRESS`.

Run `docker compose up -d --wait` to apply changes. Keep the original application key private and backed up.

## Scripts and the command line

Hantera has a small JSON API under `/api/v1` for scripts. In Settings, under **API tokens**, make a token and copy it. It's shown once. Send it as `Authorization: Bearer <token>`. A token can do whatever its person can, until it's revoked. A new password ends every token.

| Request | What it does |
|---|---|
| `GET /me` | Who the token belongs to, and their today |
| `GET /cards?q=&due=&kind=&archived=` | Cards you can see. `due` is `YYYY-MM-DD`, `today`, `tomorrow` or `+N` |
| `POST /cards` | A new card: `title`, and `often` (`once`, `daily`, `days`, `every`, `count`), `due_on`, `at` (`HH:MM`), `subtasks` |
| `GET`, `PATCH /cards/{id}` | Read or change `title`, `notes`, `due_on`, `at`, `emoji`, `difficulty`, `shared`, `archived` (`null` clears a field) |
| `POST /cards/{id}/check`, `/undo` | Tick it off (habits: `{"times": n}`), or take that back |
| `POST /cards/{id}/subtasks`, `PATCH .../subtasks/{sid}` | Add a step, or `{"done": true}` |
| `GET /lists`, `GET /lists/{id}` | Lists, and one list with its items |
| `POST /lists/{id}/items`, `PATCH`, `DELETE .../items/{item}` | Add, change (`state`: `open`, `got`, `missing`) or remove an item |

Errors come back as `{"error": "..."}` with the status.

`bin/hantera` wraps the API. It needs only Python 3. Put the address and token in `~/.config/hantera/env` and keep that file private (`chmod 600`):

```sh
HANTERA_URL=https://hantera.example.org
HANTERA_TOKEN=hantera_...
```

```sh
bin/hantera find parcel
bin/hantera move 74 tomorrow --at 09:00
bin/hantera done 74
bin/hantera buy 3 "2 milk"
```

Run `bin/hantera --help` for the rest.

## Back up or migrate

The named volume holds the database. To make a consistent local copy, run the following from the project directory and store the result somewhere private.

```sh
umask 077
docker compose exec -T web sqlite3 /data/hantera.sqlite '.backup /tmp/snapshot.sqlite'
docker compose cp web:/tmp/snapshot.sqlite ./hantera-$(date +%Y%m%d-%H%M%S).sqlite
docker compose exec web rm /tmp/snapshot.sqlite
```

For **Hantera 1**, pause writes on the old instance and make a standalone SQLite backup with `.backup`. Keep the original. On a fresh Hantera 3 instance with no accounts, run the following using a backup readable by container UID 10001.

```sh
docker compose stop scheduler
docker compose run --rm -v "$PWD/h1.sqlite:/tmp/h1.sqlite:ro" web hantera:import /tmp/h1.sqlite
docker compose up -d --wait
```

The importer checks row counts and each person's points before committing. Sign in again with existing passwords and verify the history before retiring the old instance.

## Development

Use Rust 1.99 or later. Browser tests also need Node.js, Bash, SQLite CLI and OpenSSL. They create a disposable household with sample data.

```sh
cargo test --locked
cargo build --locked
cd e2e
npm ci
npx playwright install chromium firefox
npx playwright test
```

## Contributing

[Report a bug or suggest a feature](https://github.com/dotMavriQ/Hantera/issues), or read the [contribution guide](CONTRIBUTING.md) to start working on a change.

## Licence

[GNU AGPL version 3](LICENSE). Bundled libraries retain their own licences for [htmx](docs/licenses/htmx.txt) and [Sortable](docs/licenses/Sortable.txt).
