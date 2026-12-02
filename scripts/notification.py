"""Notification service launch helper (ADR 0003, P2): the library-tools notification-service on 127.0.0.1:4183,
with its own database, RabbitMQ topology, and the provider simulator's /notifications/email as its email provider.
bank-api hands one-time contact codes to it when BANK_NOTIFICATION_URL is set.
"""
from __future__ import annotations
import os
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
BINARY = ROOT / "platform/library-tools/rust/target/debug/notification-service"
PORT = 4183
# Synthetic local values only.
INTERNAL_TOKEN = "synthetic-notification-internal-only"
PROVIDER_TOKEN = "synthetic-notification-provider-only"


def api_env(port: int = PORT) -> dict:
    """Variables bank-api needs to hand off notifications."""
    return {"BANK_NOTIFICATION_URL": f"http://127.0.0.1:{port}", "BANK_NOTIFICATION_TOKEN": INTERNAL_TOKEN}


def launch(provider_port: int, base_env: dict | None = None, port: int = PORT) -> tuple[list[str], dict]:
    if not BINARY.exists():
        raise SystemExit("notification-service is not built: run `make platform-build`.")
    env = dict(base_env if base_env is not None else os.environ)
    provider = f"http://127.0.0.1:{provider_port}/notifications"
    env.update({
        "APP_ENV": "local",
        "SERVICE_NAME": "notification-service",
        "HTTP_HOST": "127.0.0.1",
        "HTTP_PORT": str(port),
        "DATABASE_URL": "postgres://notification_service:synthetic-notification-only@127.0.0.1:15432/piggybank_notifications",
        "RABBITMQ_URL": os.environ.get("RABBITMQ_URL", "amqp://piggybank:synthetic-rabbitmq-only@127.0.0.1:14672/%2f"),
        "HTTP_INTERNAL_TOKEN": INTERNAL_TOKEN,
        "EMAIL_PROVIDER_URL": provider + "/email",
        "EMAIL_PROVIDER_TOKEN": PROVIDER_TOKEN,
        "SMS_PROVIDER_URL": provider + "/sms",
        "SMS_PROVIDER_TOKEN": PROVIDER_TOKEN,
        "WHATSAPP_PROVIDER_URL": provider + "/whatsapp",
        "WHATSAPP_PROVIDER_TOKEN": PROVIDER_TOKEN,
        "HTTP_RATE_LIMIT_PER_MINUTE": "5000",
        "DEFAULT_LOCALE": "pt-BR",
        "RUST_LOG": env.get("NOTIFICATION_LOG", "notification_service=warn,lapin=warn"),
    })
    return [str(BINARY)], env
