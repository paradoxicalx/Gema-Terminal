# Gema Sync Server Deployment Guide

`gema-server` is Gema Terminal's native Rust zero-knowledge E2EE Team Sync and WebSocket revision-push server. All vault entries remain end-to-end encrypted (`X25519 + AES-256-GCM`) on clients — the server only stores ciphertext, wrapped vault keys, and hashed session tokens.

---

## 1. Local Development & Testing

From the repository root:

```bash
GEMA_BIND_ADDR=127.0.0.1:8080 \
GEMA_DB_PATH=./data/gema-server.db \
cargo run -p gema-server
```

Then verify health:

```bash
curl -sS http://127.0.0.1:8080/health
```

In Gema Terminal → **Settings → Team & Sync**, enter `http://127.0.0.1:8080` and create/sign in to your account.

---

## 2. Coolify Deployment (Recommended PaaS)

Coolify provides automatic HTTPS/TLS and WebSocket reverse-proxying, so deploy using the **Dockerfile** build pack directly (no extra Caddy container needed).

1. **Create Resource:** In Coolify, create a **New Resource → Application** connected to this Git repository.
2. **General / Build Settings:**
   - **Build Pack:** `Dockerfile`
   - **Base Directory:** `/`
   - **Dockerfile Location:** `/packaging/server/Dockerfile`
3. **Network Settings:**
   - **Ports Exposes:** `8080`
   - **Domains:** `https://sync.example.com` (set to your domain; Coolify handles HTTPS & `wss://` automatically)
4. **Healthcheck Settings:**
   - **Enabled:** `true`
   - **Path:** `/health`
   - **Port:** `8080`
5. **Persistent Storage:**
   - Add a **Persistent Volume** mounted to **Destination Path:** `/data`
   - *(The container entrypoint automatically ensures `/data` permissions `0700` for the non-root `gema` user.)*
6. **Environment Variables (optional overrides):**
   - `GEMA_DB_PATH=/data/gema-server.db`
   - `GEMA_ALLOW_REGISTRATION=true` *(set to `false` after your team has registered)*
   - `GEMA_AUTH_RATE_LIMIT=30`
   - `RUST_LOG=info`

---

## 3. Standalone Docker Compose + Caddy HTTPS (VPS)

Gema Terminal requires `https://` (`wss://` for WebSockets) for any non-private server address. The included `Caddyfile` provisions automatic TLS certificates via Let's Encrypt.

1. Point an `A` / `AAAA` DNS record (e.g. `sync.example.com`) to your server and allow inbound ports `80` and `443`.
2. Copy the sample environment file and set `GEMA_DOMAIN`:

```bash
cd packaging/server
cp .env.example .env
# Edit .env and set GEMA_DOMAIN=sync.example.com
```

3. Build and start the stack:

```bash
docker compose up -d --build
```

4. Verify health & logs:

```bash
docker compose ps
docker compose logs -f gema-server
curl -sS https://sync.example.com/health
```

---

## 4. Standalone Systemd Service (Without Docker)

Build the single release binary from the repo root:

```bash
cargo build --release -p gema-server
sudo install -m 0755 target/release/gema-server /usr/local/bin/gema-server
sudo useradd --system --home /var/lib/gema-server --shell /usr/sbin/nologin gema || true
sudo install -d -o gema -g gema -m 0700 /var/lib/gema-server
```

Create `/etc/systemd/system/gema-server.service`:

```ini
[Unit]
Description=Gema Terminal Zero-Knowledge Sync Server
After=network.target

[Service]
User=gema
Group=gema
WorkingDirectory=/var/lib/gema-server
Environment=GEMA_BIND_ADDR=127.0.0.1:8080
Environment=GEMA_DB_PATH=/var/lib/gema-server/gema-server.db
Environment=RUST_LOG=info
ExecStart=/usr/local/bin/gema-server
Restart=on-failure
RestartSec=3

[Install]
WantedBy=multi-user.target
```

Enable and start behind Caddy or Nginx TLS reverse proxy:

```bash
sudo systemctl daemon-reload
sudo systemctl enable --now gema-server
```

---

## 5. Backups & Hardening

- **Backups:** Because SQLite runs in WAL mode, create consistent backups using SQLite's online backup command:
  ```bash
  sqlite3 /data/gema-server.db ".backup '/backups/gema-server-$(date +%F).db'"
  ```
- **Closed Team Registration:** Once initial users are registered, set `GEMA_ALLOW_REGISTRATION=false` and restart `gema-server`.
