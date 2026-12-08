-- RasterVeil API schema. Large binaries (projects, thumbnails) live in object
-- storage; PostgreSQL holds structured data and references to them.

CREATE TABLE users (
    id                  uuid PRIMARY KEY,
    -- Address as entered (trimmed), used for display and delivery.
    email               text NOT NULL CHECK (char_length(email) BETWEEN 3 AND 254),
    -- Identity key: trimmed and lowercased (see docs/architecture/backend.md).
    email_normalized    text NOT NULL UNIQUE CHECK (char_length(email_normalized) BETWEEN 3 AND 254),
    display_name        text NOT NULL CHECK (char_length(display_name) BETWEEN 1 AND 80),
    password_hash       text NOT NULL,
    email_verified_at   timestamptz,
    -- Rotated on password and security changes; invalidates every session.
    security_stamp      bytea NOT NULL CHECK (octet_length(security_stamp) = 32),
    status              text NOT NULL DEFAULT 'active' CHECK (status IN ('active', 'disabled')),
    created_at          timestamptz NOT NULL DEFAULT now(),
    updated_at          timestamptz NOT NULL DEFAULT now(),
    password_changed_at timestamptz NOT NULL DEFAULT now(),
    last_login_at       timestamptz
);

CREATE TABLE user_preferences (
    user_id    uuid PRIMARY KEY REFERENCES users (id) ON DELETE CASCADE,
    data       jsonb NOT NULL DEFAULT '{}'::jsonb CHECK (jsonb_typeof(data) = 'object'),
    updated_at timestamptz NOT NULL DEFAULT now()
);

-- Single-use, expiring tokens for email verification and password reset.
-- Only SHA-256 hashes are stored.
CREATE TABLE email_tokens (
    token_hash  bytea PRIMARY KEY CHECK (octet_length(token_hash) = 32),
    user_id     uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    purpose     text NOT NULL CHECK (purpose IN ('verify_email', 'reset_password')),
    created_at  timestamptz NOT NULL DEFAULT now(),
    expires_at  timestamptz NOT NULL,
    consumed_at timestamptz
);
CREATE INDEX email_tokens_user_purpose ON email_tokens (user_id, purpose);
CREATE INDEX email_tokens_expires ON email_tokens (expires_at);

-- TOTP secret encrypted with AES-256-GCM (key from the environment).
CREATE TABLE two_factor (
    user_id        uuid PRIMARY KEY REFERENCES users (id) ON DELETE CASCADE,
    secret_enc     bytea NOT NULL,
    enabled_at     timestamptz,
    -- Highest accepted time step: codes at or below it are rejected (replay).
    last_used_step bigint NOT NULL DEFAULT 0,
    created_at     timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE recovery_codes (
    id        bigserial PRIMARY KEY,
    user_id   uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    code_hash bytea NOT NULL CHECK (octet_length(code_hash) = 32),
    used_at   timestamptz,
    UNIQUE (user_id, code_hash)
);

-- Signed-in devices. The session cookie maps to tower-sessions' own table;
-- this table holds the user-visible metadata and enables revocation without
-- ever exposing session identifiers.
CREATE TABLE user_sessions (
    id           uuid PRIMARY KEY,
    user_id      uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    created_at   timestamptz NOT NULL DEFAULT now(),
    last_seen_at timestamptz NOT NULL DEFAULT now(),
    user_agent   text CHECK (char_length(user_agent) <= 300)
);
CREATE INDEX user_sessions_user ON user_sessions (user_id);
CREATE INDEX user_sessions_last_seen ON user_sessions (last_seen_at);

CREATE TABLE projects (
    id              uuid PRIMARY KEY,
    owner_id        uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    title           text NOT NULL CHECK (char_length(title) BETWEEN 1 AND 200),
    width           integer NOT NULL CHECK (width BETWEEN 1 AND 100000),
    height          integer NOT NULL CHECK (height BETWEEN 1 AND 100000),
    format_version  integer NOT NULL DEFAULT 1,
    -- 0 until the first version is uploaded.
    current_version integer NOT NULL DEFAULT 0 CHECK (current_version >= 0),
    -- Bytes used by all retained versions plus the thumbnail.
    size_bytes      bigint NOT NULL DEFAULT 0 CHECK (size_bytes >= 0),
    thumbnail_key   text,
    thumbnail_bytes bigint NOT NULL DEFAULT 0 CHECK (thumbnail_bytes >= 0),
    created_at      timestamptz NOT NULL DEFAULT now(),
    updated_at      timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX projects_owner_updated ON projects (owner_id, updated_at DESC);

CREATE TABLE project_versions (
    id          uuid PRIMARY KEY,
    project_id  uuid NOT NULL REFERENCES projects (id) ON DELETE CASCADE,
    version     integer NOT NULL CHECK (version >= 1),
    storage_key text NOT NULL UNIQUE,
    sha256      bytea NOT NULL CHECK (octet_length(sha256) = 32),
    size_bytes  bigint NOT NULL CHECK (size_bytes > 0),
    created_at  timestamptz NOT NULL DEFAULT now(),
    UNIQUE (project_id, version)
);

-- Objects whose database rows are gone; removed by the maintenance task so a
-- failed file deletion never leaves dangling references or blocks requests.
CREATE TABLE storage_deletions (
    storage_key text PRIMARY KEY,
    queued_at   timestamptz NOT NULL DEFAULT now(),
    attempts    integer NOT NULL DEFAULT 0
);

-- Security-relevant events (no secrets, no tokens).
CREATE TABLE audit_events (
    id         bigserial PRIMARY KEY,
    user_id    uuid REFERENCES users (id) ON DELETE SET NULL,
    event      text NOT NULL,
    ip         text,
    created_at timestamptz NOT NULL DEFAULT now(),
    details    jsonb NOT NULL DEFAULT '{}'::jsonb
);
CREATE INDEX audit_events_user ON audit_events (user_id, created_at DESC);
CREATE INDEX audit_events_created ON audit_events (created_at);
