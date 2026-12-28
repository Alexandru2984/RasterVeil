-- Database identities. Idempotent; contains no passwords (scripts/database-roles.sh sets them).
--   rasterveil         bootstrap superuser: local socket in the db container only, no password
--   rasterveil_owner   owns both schemas, runs migrations
--   rasterveil_app     the API: data only
--   rasterveil_backup  pg_dump: read only, local socket only
\set ON_ERROR_STOP on
BEGIN;
SET LOCAL lock_timeout = '5s';
SELECT pg_advisory_xact_lock(hashtext('rasterveil-database-roles')) \g /dev/null

SELECT format('CREATE ROLE %I LOGIN', name)
  FROM unnest(ARRAY['rasterveil_owner', 'rasterveil_app', 'rasterveil_backup']) AS name
 WHERE NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = name) \gexec
ALTER ROLE rasterveil_owner  NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS;
ALTER ROLE rasterveil_app    NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS;
ALTER ROLE rasterveil_backup NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS PASSWORD NULL;
GRANT pg_read_all_data TO rasterveil_backup;

-- This server holds one application. Nothing else may be reached from its roles.
REVOKE ALL ON DATABASE postgres, template1 FROM PUBLIC;
SELECT format('REVOKE ALL ON DATABASE %I FROM PUBLIC', current_database()) \gexec
SELECT format('GRANT CONNECT ON DATABASE %I TO rasterveil_owner, rasterveil_app, rasterveil_backup', current_database()) \gexec
-- The session store creates its own schema, tower_sessions.
SELECT format('GRANT CREATE ON DATABASE %I TO rasterveil_owner', current_database()) \gexec
REVOKE ALL ON SCHEMA public FROM PUBLIC;
GRANT USAGE, CREATE ON SCHEMA public TO rasterveil_owner;
GRANT USAGE ON SCHEMA public TO rasterveil_app;
SELECT 'ALTER SCHEMA tower_sessions OWNER TO rasterveil_owner; GRANT USAGE ON SCHEMA tower_sessions TO rasterveil_app'
 WHERE to_regnamespace('tower_sessions') IS NOT NULL \gexec

SELECT format('ALTER TABLE %s OWNER TO rasterveil_owner', oid::regclass)
  FROM pg_class
 WHERE relnamespace::regnamespace::text IN ('public', 'tower_sessions') AND relkind IN ('r', 'p')
   AND relowner <> 'rasterveil_owner'::regrole \gexec

SELECT format('GRANT SELECT, INSERT, UPDATE, DELETE ON ALL TABLES IN SCHEMA %I TO rasterveil_app', nspname),
       format('GRANT USAGE ON ALL SEQUENCES IN SCHEMA %I TO rasterveil_app', nspname)
  FROM pg_namespace WHERE nspname IN ('public', 'tower_sessions') \gexec
ALTER DEFAULT PRIVILEGES FOR ROLE rasterveil_owner GRANT USAGE ON SCHEMAS TO rasterveil_app;
ALTER DEFAULT PRIVILEGES FOR ROLE rasterveil_owner GRANT SELECT, INSERT, UPDATE, DELETE ON TABLES TO rasterveil_app;
ALTER DEFAULT PRIVILEGES FOR ROLE rasterveil_owner GRANT USAGE ON SEQUENCES TO rasterveil_app;

-- The API never touches the migration history. Audit events are added and expire, but never change.
SELECT 'REVOKE ALL ON public._sqlx_migrations FROM rasterveil_app'
 WHERE to_regclass('public._sqlx_migrations') IS NOT NULL \gexec
SELECT 'REVOKE UPDATE ON public.audit_events FROM rasterveil_app'
 WHERE to_regclass('public.audit_events') IS NOT NULL \gexec
COMMIT;
