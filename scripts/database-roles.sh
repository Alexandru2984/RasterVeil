#!/usr/bin/env bash
# Database identities of the running stack (infra/db/roles.sql). Passwords come from the secret files, which are
# generated when missing, and go to PostgreSQL over standard input; they are never printed.
#
#   scripts/database-roles.sh secrets      # creates the missing password files
#   scripts/database-roles.sh apply        # roles, grants and passwords; safe to repeat
#   scripts/database-roles.sh close-admin  # removes the superuser password once the API uses its own role
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"
secrets="${RASTERVEIL_SECRETS_DIR:-infra/secrets}"
db="${RASTERVEIL_PROJECT:-rasterveil}-db"
admin() { docker exec -i "$db" psql -X -q -At -v ON_ERROR_STOP=1 -U rasterveil -d rasterveil; }

case "${1:-}" in
  secrets)
    for f in db_owner_password db_app_password; do
      [[ -s "$secrets/$f" ]] && continue
      head -c 32 /dev/urandom | base64 | tr -d '/+=\n' > "$secrets/$f"
      chmod 644 "$secrets/$f" # readable by the container users; the directory stays 700
    done
    ;;
  apply)
    admin < infra/db/roles.sql
    {
      echo "SET log_statement = 'none'; SET log_min_error_statement = 'panic'; BEGIN;"
      for role in owner app; do
        printf "ALTER ROLE rasterveil_%s PASSWORD '%s';\n" "$role" "$(< "$secrets/db_${role}_password")"
      done
      echo "COMMIT;"
    } | admin 2>/dev/null || { echo "Setting the role passwords failed." >&2; exit 1; }
    for role in owner app; do
      # Over the network address, where a password is required.
      found="$({ cat "$secrets/db_${role}_password"; echo; } | docker exec -i "$db" sh -c 'IFS= read -r PGPASSWORD; export PGPASSWORD
        exec psql -X -q -At -h "$(hostname -i)" -U "$1" -d rasterveil -c "SELECT current_user"' sh "rasterveil_$role")"
      [[ "$found" == "rasterveil_$role" ]] || { echo "Login check failed for rasterveil_$role." >&2; exit 1; }
    done
    echo "Database roles ready."
    ;;
  close-admin)
    admin < infra/db/roles.sql # again, for tables that the first migration created
    others="$(echo "SELECT DISTINCT usename FROM pg_stat_activity WHERE client_addr IS NOT NULL
                    AND usename NOT IN ('rasterveil_app', 'rasterveil_owner')" | admin)"
    [[ -z "$others" ]] || { echo "Still connected with another role: $others" >&2; exit 1; }
    echo "ALTER ROLE CURRENT_USER PASSWORD NULL;" | admin
    echo "The superuser is reachable only from inside the database container."
    ;;
  *) echo "usage: $0 secrets|apply|close-admin" >&2; exit 2 ;;
esac
