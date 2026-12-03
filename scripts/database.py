#!/usr/bin/env python3
"""Provision synthetic local runtime roles; no real provider credentials are involved.

The server is reached by executing psql inside its container: the Compose container by default, or the command in
BANK_POSTGRES_EXEC (P7: `kubectl ... exec -i postgres-0 -c postgres --` for the kind cluster)."""
import os
import shlex
import subprocess

EXEC = shlex.split(os.environ.get("BANK_POSTGRES_EXEC", "podman exec -i piggybank-postgres-1"))

def psql(database, sql):
    subprocess.run(EXEC+["psql","-U","dev_admin","-d",database,"-v","ON_ERROR_STOP=1"],input=sql,text=True,check=True,stdout=subprocess.DEVNULL)

def database_exists(name):
    return subprocess.run(EXEC+["psql","-U","dev_admin","-d","postgres","-At","-c",f"SELECT 1 FROM pg_database WHERE datname='{name}'"],capture_output=True,text=True,check=True).stdout.strip()=="1"

modules = ["platform", "identity", "core", "controls", "journeys", "payments", "finance", "documents", "data", "simulator"]
statements=[]
for module in modules:
    statements.append(f"""DO $$ BEGIN
      IF NOT EXISTS (SELECT FROM pg_roles WHERE rolname='bank_{module}') THEN
        CREATE ROLE bank_{module} LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOINHERIT PASSWORD 'synthetic-{module}-only';
      END IF;
    END $$;""")
# Microservices P2 (ADR 0003): the library-tools notification service owns its own database and login role.
statements.append("""DO $$ BEGIN
  IF NOT EXISTS (SELECT FROM pg_roles WHERE rolname='notification_service') THEN
    CREATE ROLE notification_service LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOINHERIT PASSWORD 'synthetic-notification-only';
  END IF;
END $$;""")
# P3: iam-service owns its own database and login role too.
statements.append("""DO $$ BEGIN
  IF NOT EXISTS (SELECT FROM pg_roles WHERE rolname='iam_service') THEN
    CREATE ROLE iam_service LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOINHERIT PASSWORD 'synthetic-iam-only';
  END IF;
END $$;""")
# P7: configuration-service is the system of record for projected configuration; its own database and role.
statements.append("""DO $$ BEGIN
  IF NOT EXISTS (SELECT FROM pg_roles WHERE rolname='configuration_service') THEN
    CREATE ROLE configuration_service LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOINHERIT PASSWORD 'synthetic-configuration-only';
  END IF;
END $$;""")
psql("piggybank","\n".join(statements))
for name, owner in [("piggybank_notifications","notification_service"),("piggybank_iam","iam_service"),("piggybank_configuration","configuration_service")]:
    if not database_exists(name):
        psql("postgres",f"CREATE DATABASE {name} OWNER {owner};")
print("Synthetic module runtime roles and the notification, IAM and configuration service databases provisioned; no schema ownership granted.")
