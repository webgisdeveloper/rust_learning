# Cloudflare R2 CLI

A Rust command line tool to upload, list, download, delete, stat and presign files on Cloudflare R2 (S3-compatible API). Uses `aws-sdk-s3` and streams via `ByteStream::from_path`.

## Features

- `upload` subcommand: Upload one or more local files to R2 (optional description metadata, `--folder` prefix, wildcards).
- `list` subcommand: Enumerate objects in a bucket (supports pagination, prefixes, and detailed output).
- `download` subcommand: Stream an object to a local file without loading it entirely into memory. Multi-file downloads are atomic and refuse basename collisions.
- `delete` subcommand: Delete an object, or a wildcard set after confirmation (or `--yes`).
- `stat` subcommand (aliases `head`, `info`): Show metadata for a single object via `HeadObject` without downloading (supports `--json` for scripting).
- `presign` subcommand: Generate SigV4 presigned URLs for GET or PUT without network I/O (supports `--expires`, `--method`, `--content-type`).
- Credentials via env vars or flags (flags override env).
- Endpoint auto-derived from `R2_ACCOUNT_ID` → `https://{account_id}.r2.cloudflarestorage.com` or explicit `R2_ENDPOINT`.
- Content-Type auto-detected via `mime_guess` for uploads, overridable with `--content-type`.
- Optional file description stored in metadata via `-d` / `--description` flag (`x-amz-meta-description`).
- Automatically attaches computer hostname in object metadata under key `host` (`x-amz-meta-host`).
- Streaming upload (no full file buffering), `--verbose` logging, proper exit codes.
- Wildcards on upload, download, and delete. `*`, `?`, and `[...]` do not match `/`. Use `**` to match across prefixes (`**/*.jpg`, `images/**/*.png`). Quote patterns so the shell does not expand them against local files.
- Wildcard deletes print the resolved keys and prompt, unless `--yes` is passed (required when stdin is not a terminal).
- `.env` support via `dotenvy`. A missing file is ignored; a malformed file prints a warning.

## Prerequisites

Create an R2 bucket and API token: Cloudflare dashboard → R2 → Manage R2 API Tokens. You'll need:

- `R2_ACCOUNT_ID` — Cloudflare account ID
- `R2_ACCESS_KEY_ID` / `R2_SECRET_ACCESS_KEY` — token credentials
- `R2_BUCKET` — bucket name

See https://developers.cloudflare.com/r2/api/tokens/ and https://developers.cloudflare.com/r2/examples/aws/aws-sdk-rust/

## Install

```bash
cargo build --release
# binary at target/release/cloudflare_r2
cargo install --path .
```

## Usage

### Upload

```bash
# Upload using explicit flags
cloudflare_r2 upload ./photo.jpg --bucket my-bucket --key images/photo.jpg \
  --account-id $R2_ACCOUNT_ID --access-key $R2_ACCESS_KEY_ID --secret-key $R2_SECRET_ACCESS_KEY

# Upload with optional description metadata (-d / --description)
cloudflare_r2 upload ./photo.jpg --bucket my-bucket -d "Vacation photo"

# Upload using env vars (recommended)
export R2_ACCOUNT_ID=abc123
export R2_ACCESS_KEY_ID=...
export R2_SECRET_ACCESS_KEY=...
export R2_BUCKET=sdk-example

cloudflare_r2 upload ./README.md --verbose
# key defaults to basename: README.md
cloudflare_r2 upload ./README.md --key test/README.md --description "Project README file" --verbose

# Upload every gif in the current directory under a prefix.
# Quote the pattern. --key and --content-type are rejected for more than one file.
cloudflare_r2 upload "*.gif" --bucket $R2_BUCKET --folder images

# Recursive upload. Matching directories are skipped; only files are uploaded.
cloudflare_r2 upload "**/*.jpg" --bucket $R2_BUCKET --folder photos
```

Two local files that would share an object key (for example `a/photo.jpg` and `b/photo.jpg` without distinct `--key` values) are rejected instead of overwriting each other.

### List

```bash
# List all objects in bucket
cloudflare_r2 list --bucket $R2_BUCKET

# List with prefix (e.g. images folder)
cloudflare_r2 list --bucket $R2_BUCKET --prefix images/

# List with detailed output (size, last modified, host metadata, description metadata)
cloudflare_r2 list --bucket $R2_BUCKET --long

# Combine prefix and detailed output
cloudflare_r2 list --bucket $R2_BUCKET --prefix images/ --long --verbose
```

### Download

```bash
# Download to the filename from the object key: ./README.md
cloudflare_r2 download test/README.md --bucket $R2_BUCKET

# Download to a specific path, creating parent directories when needed
cloudflare_r2 download images/photo.jpg --bucket $R2_BUCKET --output ./downloads/photo.jpg

# Overwrite an existing local file
cloudflare_r2 download images/photo.jpg --bucket $R2_BUCKET --output ./photo.jpg --force --verbose
```

Without `--output`, the destination uses the filename portion of the object key. Existing files are protected by default; use `--force` to overwrite them. The body is written to a hidden partial file and renamed into place, so a failed download does not truncate an existing file.

```bash
# Quote the pattern. `*` does not match `/`; `**` does.
cloudflare_r2 download "images/*.jpg" --bucket $R2_BUCKET --output ./downloads
cloudflare_r2 download "**/*.jpg" --bucket $R2_BUCKET --output ./downloads
```

Multiple keys are saved by filename. `images/a.jpg` and `other/a.jpg` are refused rather than written to the same path.

### Delete

```bash
# Delete an object by key
cloudflare_r2 delete test/README.md --bucket $R2_BUCKET --verbose

# Delete every jpeg directly under images/. `*` does not cross `/`.
# Prints the resolved keys and prompts. Pass --yes to skip the prompt.
cloudflare_r2 delete "images/*.jpg" --bucket $R2_BUCKET

# Recursive delete. `delete "*"` only removes keys that contain no `/`.
cloudflare_r2 delete "**/*.jpg" --bucket $R2_BUCKET --yes
```

Quote patterns. An unquoted `delete *.jpg` is expanded by the shell to local filenames, and those literal keys are what get deleted. A single missing literal key is an error. Multi-key and wildcard deletes use `DeleteObjects` and do not fail when an already-absent key is included.

### Stat

```bash
# Show human-readable metadata for a single object
cloudflare_r2 stat test/README.md --bucket $R2_BUCKET --verbose

# Machine-readable JSON for scripting. Missing fields are null, not "-".
cloudflare_r2 stat images/photo.jpg --bucket $R2_BUCKET --json | jq .size

# Aliases: head and info
cloudflare_r2 head images/photo.jpg --bucket $R2_BUCKET
cloudflare_r2 info images/photo.jpg --bucket $R2_BUCKET --json
```

### Presign

```bash
# GET (download) URL valid 1h
cloudflare_r2 presign test/README.md --bucket $R2_BUCKET --expires 3600 --verbose
curl "$(cloudflare_r2 presign test/README.md --bucket $R2_BUCKET)" -o /tmp/out

# PUT (upload) URL valid 10m with content-type (browser-direct)
cloudflare_r2 presign uploads/photo.jpg --method put --expires 600 --content-type image/jpeg --bucket $R2_BUCKET
curl -X PUT --data-binary @photo.jpg -H "Content-Type: image/jpeg" "$(cloudflare_r2 presign uploads/photo.jpg --method put --expires 600 --content-type image/jpeg --bucket $R2_BUCKET)"
```

### Global Options

- `-v, --verbose`: Enable verbose logging of endpoints, buckets, and counts.

### Env Var Table

| Flag | Env | Required | Description |
|------|-----|----------|-------------|
| `--bucket` | `R2_BUCKET` | yes | R2 bucket name |
| `--access-key` | `R2_ACCESS_KEY_ID` | yes | R2 API token Access Key ID |
| `--secret-key` | `R2_SECRET_ACCESS_KEY` | yes | R2 API token Secret Access Key |
| `--account-id` | `R2_ACCOUNT_ID` | yes *or* `--endpoint` | Cloudflare Account ID |
| `--endpoint` | `R2_ENDPOINT` | yes *or* `--account-id` | Full R2 endpoint URL |

`--endpoint` takes precedence over `--account-id`.

## Verification

```bash
cargo check
cargo clippy -- -D warnings
cargo fmt --check
cargo test

# Real R2 test: upload, list, then download
cargo run -- upload ./README.md --bucket $R2_BUCKET --key test/README.md --verbose
cargo run -- list --bucket $R2_BUCKET --prefix test/ --long --verbose
cargo run -- download test/README.md --bucket $R2_BUCKET --output /tmp/README.out --force --verbose
diff README.md /tmp/README.out
```

## Error Handling

- Missing file (upload) → `Error: file not found: ...` exit 1
- Directory (upload) → `Error: not a file: ... (directories not supported)` exit 1
- Missing object (download) → `Error: object not found in s3://<bucket>/<key>` exit 1
- Missing object (delete, single literal key) → `Error: file not found: s3://<bucket>/<key>` exit 1
- Wildcard delete without a terminal and without `--yes` → `Error: refusing to delete wildcard matches without a terminal; pass --yes to confirm` exit 1
- Declined wildcard delete → `Error: aborted` exit 1
- Download basename collision → `Error: multiple objects map to ...` exit 1
- Upload key collision → `Error: multiple files map to object key ...` exit 1
- `--content-type` with multiple files → `Error: cannot use --content-type with multiple files / wildcard patterns...` exit 1
- Missing object (stat) → `Error: file not found: s3://<bucket>/<key>` exit 1
- Invalid expires (presign) → clap error `invalid value '…' for '--expires <EXPIRES>'` exit 2 (must be 1..604800)
- Invalid method (presign) → clap error `invalid value '…' for '--method <METHOD>'` exit 2 (get|put)
- No subcommand → help exit 2
- Missing required args → clap error exit 2
- Bad creds / wrong endpoint / network → `... failed — check bucket, credentials, endpoint and network` with SDK cause, exit 1
- Success → `Uploaded ...` or object list, exit 0
