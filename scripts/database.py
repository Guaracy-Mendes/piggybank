#!/usr/bin/env python3
"""Provision synthetic local runtime roles; no real provider credentials are involved."""
import subprocess

def psql(database, sql):
    subprocess.run(["podman","exec","-i","piggybank-postgres-1","psql","-U","dev_admin","-d",database,"-v","ON_ERROR_STOP=1"],input=sql,text=True,check=True,stdout=subprocess.DEVNULL)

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
psql("piggybank","\n".join(statements))
exists=subprocess.run(["podman","exec","piggybank-postgres-1","psql","-U","dev_admin","-d","postgres","-At","-c","SELECT 1 FROM pg_database WHERE datname='piggybank_notifications'"],capture_output=True,text=True,check=True).stdout.strip()
if exists!="1":
    psql("postgres","CREATE DATABASE piggybank_notifications OWNER notification_service;")
exists=subprocess.run(["podman","exec","piggybank-postgres-1","psql","-U","dev_admin","-d","postgres","-At","-c","SELECT 1 FROM pg_database WHERE datname='piggybank_iam'"],capture_output=True,text=True,check=True).stdout.strip()
if exists!="1":
    psql("postgres","CREATE DATABASE piggybank_iam OWNER iam_service;")
print("Synthetic module runtime roles and the notification and IAM service databases provisioned; no schema ownership granted.")
