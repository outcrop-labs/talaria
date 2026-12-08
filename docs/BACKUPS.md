# Backups

What a snapshot contains, how to take one on a schedule, and — the part that
actually matters — how to put it back.


Two commands, no daemon:

```
bun talaria backup [dest-dir]                     # take a snapshot
bun talaria restore <snapshot-dir> [--target …]   # put one back
```

Neither schedules itself. Point cron or a systemd timer at `backup`; the
api's job table is a later milestone and will invoke
the same command rather than reimplement it.

## What's in a snapshot

One directory per run, named for the UTC minute it started (`20260731T184421Z`):

| File | What |
|---|---|
| `db.sql.gz` | `pg_dump` of the whole catalog — plain SQL, `--clean --if-exists --no-owner --no-privileges` |
| `uploads.tar.gz` | every upload blob, flat, named `<upload-id><ext>` |
| `app-data.tar.gz` | each installed app's database (`pg_dump` when the container is up, else stopped `pg/`), plus `db.env` and compose file. Older snapshots omit this file; restore skips it. |
| `manifest.txt` | when, from which database, which storage mode + bucket. Identifiers only, never credentials |
| `SHA256SUMS` | checksums of the files above; `talaria restore` verifies them before touching anything |

The blob archive has the **same shape in every storage mode** — the filename is
both what `uploads.ts` writes on local disk and the tail of every bucket key. So
a snapshot taken from local disk restores into a bucket and vice versa.

Everything is written to `<stamp>.partial` and renamed only when the run
succeeds, so a half-written snapshot never looks complete and retention can
never delete a good one in favour of a broken one.

## What is deliberately not backed up

- **Redis** — sessions and ephemeral state. Losing it signs everyone out; that's
  the entire blast radius.
- **Qdrant** — every vector is re-derivable from Postgres by reindexing
  (Agent policy → Knowledge search).
- **`fleet/`** — rendered agent configs and compose files, regenerated from the
  database by `POST /api/fleet/render`. That includes `fleet/.env`: every agent's
  `tak_` credential is kept sealed in `agent_keys` (which *is* in the dump), and
  the renderer **rewrites** each `TALARIA_AGENT_KEY_<SLUG>` line from the database
  rather than skipping one that already exists — so a restore against a preserved
  `.env` converges instead of leaving containers presenting dead secrets. Render
  after a restore, then roll any agent whose credential changed
  ([AGENT-KEY-MIGRATION.md](./AGENT-KEY-MIGRATION.md)).
- **App builds** (`TALARIA_APP_BUILDS_DIR`) — this instance recompiles them
  against the host runtime.
- **`TALARIA_SECRET_KEY`** — and this one needs saying out loud:

> **The root secret is not in the backup, and the backup is useless without it.**
> Provider API keys, Google refresh tokens and per-agent secrets are in the dump
> as ciphertext, and the data keys that decrypt them (`secret_keys`) are in there
> *wrapped by a key derived from `TALARIA_SECRET_KEY`*, which lives only in
> `ui/.env`. Restore a database with a different root secret and every stored
> credential is unrecoverable — see [ENCRYPTION.md](./ENCRYPTION.md). Keep the
> root secret somewhere a snapshot isn't: a password manager, a sealed envelope,
> your secrets store.

## Requirements

`pg_dump` and `psql` on the `PATH`, **or** Docker — the CLI borrows the clients
from a throwaway `postgres:16-alpine` container on the host network when the
host has none. Bucket storage additionally needs `rclone` or Docker; the
fallback image is `rclone/rclone:1.71`. Override the images with
`TALARIA_PG_IMAGE` / `TALARIA_RCLONE_IMAGE`; bump the Postgres one together
with the server, since `pg_dump` refuses a server newer than itself.

`mc` used to fill this role and no longer exists anywhere public — MinIO
deleted the `docker.io/minio` namespace, `quay.io/minio/mc` answers 401 to an
anonymous pull, and `dl.min.io` returns 410 Gone. A leftover `TALARIA_MC_IMAGE`
is therefore **ignored with a warning** rather than honoured: the argv is
rclone's, so an mc image would fail on the first flag instead of at the pull.

The container fallback uses `--network host`, which is a Linux thing. On
macOS/Windows install the Postgres client instead.

## Storage modes

`talaria backup` reads `app_settings.storage_config` — the same row Admin →
Storage writes — and handles whichever mode is configured:

| Mode | Where the blobs are | What the command needs |
|---|---|---|
| `local` | `TALARIA_UPLOADS_DIR` (default the api process's `cwd/.uploads` — `api/.uploads` in dev) | nothing |
| `internal` | the bundled object-storage container | `TALARIA_S3_*` from `ui/.env` — the same values the app uses |
| `s3` | your external bucket | endpoint/bucket/key come from the database; **the secret key must be supplied** |

That last row is deliberate. An external bucket's secret is *sealed* in
`app_settings` (secretbox), and a backup must not need the app's decryption keys
to run — otherwise the backup path becomes a second way to unwrap every secret
you own. So hand it over out of band:

```sh
export TALARIA_BACKUP_S3_ACCESS_KEY=…   # restore only; backup reads it from the DB
export TALARIA_BACKUP_S3_SECRET_KEY=…
```

## Migrating off MinIO

The built-in bucket used to be MinIO. It is now
[versitygw](https://github.com/versity/versitygw) with its posix backend, because
MinIO withdrew public distribution entirely in September 2026: the repository is
archived, the `docker.io/minio` namespace was deleted, `quay.io/minio/minio` and
`quay.io/minio/mc` answer 401 to an anonymous pull, and `dl.min.io` returns 410
Gone. There is no public source for those images any more.

**The two engines do not share an on-disk format**, so the swap uses a new
`storage-data` volume and leaves `minio-data` untouched. An instance with
uploads has to carry them across, and the copy has to happen **while the old
MinIO container can still be started** — it is the only thing that can read
`minio-data`.

Stage through the host, so the two engines never need to be up at once:

```sh
# 1 ─ BEFORE updating the checkout, with the old stack still running,
#     copy every object out to the host.
mkdir -p ~/talaria-blobs
docker run --rm --network container:talaria-minio-1 \
  -e RCLONE_CONFIG=/dev/null \
  -e RCLONE_CONFIG_OLD_TYPE=s3 -e RCLONE_CONFIG_OLD_PROVIDER=Other \
  -e RCLONE_CONFIG_OLD_ENDPOINT=http://127.0.0.1:9000 \
  -e RCLONE_CONFIG_OLD_ACCESS_KEY_ID="$TALARIA_S3_ACCESS_KEY" \
  -e RCLONE_CONFIG_OLD_SECRET_ACCESS_KEY="$TALARIA_S3_SECRET_KEY" \
  -e RCLONE_CONFIG_OLD_REGION=us-east-1 \
  -v ~/talaria-blobs:/out \
  rclone/rclone:1.71 copy old:talaria /out

# 2 ─ update and bring the stack up: `storage` replaces `minio`, empty.
bun talaria deploy update

# 3 ─ copy the staged objects into the new bucket.
docker run --rm --network container:talaria-storage-1 \
  -e RCLONE_CONFIG=/dev/null \
  -e RCLONE_CONFIG_NEW_TYPE=s3 -e RCLONE_CONFIG_NEW_PROVIDER=Other \
  -e RCLONE_CONFIG_NEW_ENDPOINT=http://127.0.0.1:9000 \
  -e RCLONE_CONFIG_NEW_ACCESS_KEY_ID="$TALARIA_S3_ACCESS_KEY" \
  -e RCLONE_CONFIG_NEW_SECRET_ACCESS_KEY="$TALARIA_S3_SECRET_KEY" \
  -e RCLONE_CONFIG_NEW_REGION=us-east-1 \
  -v ~/talaria-blobs:/in \
  rclone/rclone:1.71 copy /in new:talaria
```

`copy`, never `sync`: `sync` deletes anything at the destination that is not at
the source, and step 3 runs against the bucket you are trying to fill.

Verify before deleting anything — open an attachment in the UI, or count both
sides. The blobs are plain files under the new engine, so the destination is
directly inspectable:

```sh
docker exec talaria-storage-1 find /data/talaria -type f | wc -l
find ~/talaria-blobs -type f | wc -l
```

Keep `minio-data` until that matches. `talaria deploy down --volumes` removes
`storage-data` but not the orphaned `minio-data`; drop it by hand with
`docker volume rm talaria_minio-data` once the new bucket is proven.

## Configuration

Every knob is an environment variable; a value already exported always beats
`ui/.env`, so one checkout can back up a remote instance.

| Variable | Default | Meaning |
|---|---|---|
| `TALARIA_BACKUP_DIR` | `backups` (or `[dest-dir]`) | where snapshots land. Created with a self-ignoring `.gitignore` |
| `TALARIA_BACKUP_KEEP` | `7` | how many snapshots to keep; `0` disables pruning (same as `--keep 0`) |
| `TALARIA_ENV_FILE` | `ui/.env` | which env file to read `DATABASE_URL` etc. from |
| `TALARIA_BACKUP_S3_ACCESS_KEY` / `_SECRET_KEY` | — | external-bucket credentials (see above) |
| `TALARIA_BACKUP_S3_ENDPOINT` / `_BUCKET` / `_PREFIX` | the manifest's | restore-time overrides — send a restore to a drill bucket or a new provider |

Retention only ever considers directories that carry a `manifest.txt`; anything
else you keep in the backup folder is left alone — and doesn't consume one of
the keep slots, so a stray directory can't silently shrink how many real
snapshots survive.

## Scheduling

Daily at 03:15, keeping a fortnight:

```cron
15 3 * * *  cd /srv/talaria && TALARIA_BACKUP_KEEP=14 /home/you/.bun/bin/bun cli/bin/talaria.ts backup /var/backups/talaria >>/var/log/talaria-backup.log 2>&1
```

Cron's `PATH` is minimal and `bun` usually lives outside it (`~/.bun/bin`), so
spell the binary absolutely — or set `PATH=` at the top of the crontab. The
`bun talaria` alias needs bun on `PATH` for the same reason; the absolute
`cli/bin/talaria.ts` form is the one that always works.

`backup` exits non-zero on any failure — including a dump that lost its
connection half way, which is checked for explicitly — so a cron MAILTO or a
systemd `OnFailure=` is a real alert.

**The local copy is not the backup.** Copy the snapshot directory somewhere the
machine can't reach (`rclone`/`rsync` to a different provider, or object-lock on
the bucket you sync into). This command gives you the artifact; getting it
offsite is still yours.

## Restoring

Restore is destructive: the dump drops and recreates every object it owns.

1. **Stop the app** (and any app-DB containers). It runs migrations as it boots
   (and on its first query as a backstop) and holds a pool open; neither survives
   the schema being swapped underneath it.
2. **Point at the right database.** `--target` beats `DATABASE_URL`, which beats
   `ui/.env`. Restoring into a *new, empty* database and repointing the app is
   always safer than restoring over a live one.
3. **Run it.**

   ```sh
   bun talaria restore backups/20260731T184421Z --target postgres://talaria:talaria@127.0.0.1:5544/talaria
   ```

   It verifies `SHA256SUMS`, prints the target, and asks you to type `restore`
   (`--yes` for automation; it refuses to run non-interactively without it).
   `--db-only` / `--uploads-only` restore one half (and skip `app-data.tar.gz`).
   A full restore extracts app databases into `TALARIA_APP_DATA_DIR` (default
   `app-data/` at the repo root) and chmods each `db.env` to 0600.
4. **Start the app.** Migrations pick up from wherever `schema_migrations` left
   off in the restored dump, so an older snapshot forward-migrates on boot.
   App Postgres containers spawn on first use and apply `dump.sql` if present.
5. **Verify by using it.** Sign in and open a message attachment — one click
   exercises the catalog and the blobs. Open an app surface to prove its DB.


Blobs go back to *this* instance's configured location, not the source's: local
mode extracts into `TALARIA_UPLOADS_DIR`, bucket modes mirror back up to the
bucket named in the manifest (or the `TALARIA_BACKUP_S3_*` overrides).

**In a dev worktree** ([`WORKTREES.md`](./WORKTREES.md)), a restore writes only
what the worktree owns, and refuses with the reason before it changes anything:

- **A shell `DATABASE_URL`, or a `TALARIA_ENV_FILE` whose `DATABASE_URL`, differs
  from the worktree's `ui/.env`.** Without `--target`, which one you mean is a
  guess. Whether the checkout is a worktree is read from its own `ui/.env`, so an
  env file pointed at main's does not switch these rules off.
- **Blobs in internal mode.** A worktree has no object storage of its own, and its
  app keeps blobs in the main stack's, so the blob half would write into main's
  bucket. Use `--db-only`.
- **Blobs in s3 mode, unless `TALARIA_BACKUP_S3_BUCKET` (or `_ENDPOINT`) names the
  bucket.**
- **An uploads or app-data dir outside the worktree,** inherited from main's env.

`backup` in a worktree reads the worktree's own database, its app databases and its
dirs. In internal mode it reads the blobs from the main stack's storage, because
that is where the worktree's app keeps them. Run both as `bun talaria …` from
inside the worktree. The installed `talaria` shim runs the primary's CLI and
refuses there.

## The drill

A backup nobody has restored is not a backup. This one takes five minutes and
touches nothing live — it restores into a throwaway container on a port the dev
stack doesn't use:

```sh
# 1. a scratch Postgres, nowhere near the dev one
docker run -d --name talaria-restore-drill -e POSTGRES_USER=talaria \
  -e POSTGRES_PASSWORD=talaria -e POSTGRES_DB=talaria -p 55999:5432 postgres:16-alpine

# 2. restore the newest snapshot's database half into it. --db-only, because the
#    blob half would land in this instance's LIVE storage.
bun talaria restore "$(ls -d backups/*Z | tail -1)" \
  --target postgres://talaria:talaria@127.0.0.1:55999/talaria --db-only --yes

# 3. does it hold the data you expect?
docker exec talaria-restore-drill psql -U talaria -d talaria \
  -c "select count(*) from users" -c "select count(*) from tasks" \
  -c "select max(created_at) from messages"

# 4. throw it away
docker rm -f talaria-restore-drill
```

Step 3 is the whole point: a row count and a recent timestamp tell you the
snapshot is *current*, not merely well-formed. For the blob half, run
`--uploads-only` with `TALARIA_UPLOADS_DIR` set to a scratch directory (local
mode) or `TALARIA_BACKUP_S3_BUCKET` set to a scratch bucket (bucket modes), then
diff the result against the live one.

## Known limits

- **RPO is the interval.** This is a full dump, not WAL archiving — everything
  since the last run is lost in a hard failure. Continuous archiving is a
  separate piece of work if the product ever promises better.
- **The dump is not encrypted.** It contains ciphertext for secrets but plain
  rows for everything else. Encrypt it wherever you store it offsite.
- **The connection string is an argument** to `pg_dump`/`psql`, so it's briefly
  visible in the process list. On a shared host, use a `.pgpass`-style URL
  without an inline password.
- **Large buckets need transient disk** equal to the blob total: bucket modes
  mirror to the staging directory before archiving it.
