# Piggybank — Banco digital

**Idiomas:** [English](README.md) · [Português (Brasil)](README.pt-BR.md) · Español (México)

> Traducción del [README en inglés](README.md), que sigue siendo la referencia. Pendiente de revisión por un hablante nativo. La evidencia de ingeniería, los ADR y las especificaciones permanecen en inglés (ADR 0003).

La [vista previa de consumo e inversiones con la plantilla oficial](docs/implementation/ui/ARCHITECTURE.md) amplía la base bancaria esencial. Usa el [recorrido local de punta a punta de la experiencia del cliente](docs/implementation/ui/LOCAL_CX_TEST.es-MX.md) y el [registro de cobertura de las 32 pantallas](docs/implementation/ui/SCREEN_COVERAGE.md). Hay un [manual de usuario con capturas](docs/manual/MANUAL.pt-BR.md) del portal del cliente y de la central de operaciones (en portugués de Brasil).

Este repositorio contiene una propuesta de requisitos de producto, modelos C4/UML editables y una aplicación local sintética en evolución, basada en la imagen *Digital Bank Logical Architecture* proporcionada (que se guarda fuera de este repositorio). La [implementación actual](docs/implementation/README.md) distingue las capacidades que funcionan del diseño objetivo completo.

**Base del producto:** borrador v1.0, 2026-10-22. La imagen es la única fuente de producto proporcionada. Los requisitos, límites de versión, interfaces, topología de despliegue y metas numéricas son propuestas, salvo que se marquen explícitamente como observaciones de la imagen. El avance y la evidencia de la implementación se registran por separado en el backlog.

**Arquitectura ([ADR 0003](docs/decisions/0003-microservices-architecture.md), en inglés).** La aplicación se ejecuta como siete servicios de dominio: controls, onboarding, ledger, documents, data, payments y finance. Cada uno tiene su propia API, worker, rol de base de datos, outbox e inbox. Están detrás de `gateway-service`, de dos BFF que renderizan la primera página en el servidor antes de que las SPA de React tomen el control, y de un `api-router` guiado por el contrato. El inicio de sesión usa OIDC a través de `iam-service`, y los eventos viajan por RabbitMQ ([catálogo de eventos](contracts/events/catalog.json)). Cada servicio lee solo su propio schema, y el ledger sigue siendo la única autoridad sobre el dinero. Los portales, las páginas renderizadas en el servidor, la app nativa, las páginas de inicio de sesión y los mensajes están disponibles en pt-BR (predeterminado), inglés y es-MX. REST y eventos son los estilos de API ([ADR 0004](docs/decisions/0004-api-styles.md)). Se ejecuta en Compose o Kubernetes.

| Documento | Propósito |
| --- | --- |
| [Estado de avance de la implementación](docs/implementation/COMPLETION_STATUS.md) | Conteo actual de paquetes, alcance terminado, trabajo pendiente, validación y estado del despliegue |
| [Implementación actual y diagramas de ejecución](docs/implementation/README.md) | Alcance implementado, modelos C4/UML locales y trabajo pendiente explícito |
| [Plan de implementación](docs/IMPLEMENTATION_PLAN.md) | Orden de ejecución, base técnica, límites local/proveedor, validación y criterios de versión |
| [Paquetes de trabajo](docs/implementation/WORK_PACKAGES.md) | 41 paquetes accionables con dependencias, asignación de requisitos y condiciones de cierre |
| [Requisitos de producto](docs/PRD.md) | Visión, alcance, personas, recorridos, requisitos funcionales, reglas de negocio, metas de calidad, entrega, riesgos y aceptación |
| [Especificación de arquitectura](docs/ARCHITECTURE.md) | Mapeo de la fuente al objetivo, responsabilidades, contratos de integración, comportamiento del libro mayor, eventos, seguridad y despliegue |
| [Trazabilidad y validación](docs/TRACEABILITY.md) | Cada capacidad de la fuente, grupo de requisitos, modelo y escenario de aceptación vinculados entre sí |
| [Catálogo y galería de diagramas](docs/diagrams/README.md) | Niveles C4 1–4, vistas dinámicas y de despliegue y modelos UML detallados, con vistas previas SVG |
| [Runbook de los servicios de dominio](docs/runbooks/microservices.md) (en inglés) | Los siete servicios: datos propios, puertos, eventos y colas, verificaciones de salud, síntomas y acciones, despliegue y simulacros de resiliencia por servicio |
| [Runbook de Kubernetes](docs/runbooks/kubernetes.md) (en inglés) | Clúster kind local en Podman y el overlay Kustomize de nube: workloads, políticas de red, servicios de plataforma, despliegue y verificaciones |
| [Paquetes de despliegue en GCP y AWS](docs/deployment/README.md) | Runbooks de nube paso a paso, Terraform, contenedores, túneles de operador y respaldo/restauración |
| [Registro de validación](docs/VALIDATION.md) | Verificaciones realmente hechas a este paquete de documentación y sus límites |

La imagen de origen acredita a **AlphaMille / Victor Yaromin** como fuente y a **Simon Koci** por el diseño visual. Esos créditos describen la imagen proporcionada; no son un respaldo de esta especificación propuesta.

Los paquetes WP-01–WP-24 están terminados dentro del alcance local sintético documentado. La [evidencia de cierre del WP-24 esencial](docs/implementation/evidence/WP-24-complete.md) y la [decisión de alcance](docs/implementation/wp24-essential-scope.md) registran el ciclo financiero y los aplazamientos deliberados. El R1 completo y la calificación para producción siguen pendientes.

## Idiomas de la aplicación

Los portales del cliente y del personal, la app nativa, las páginas de inicio de sesión del emisor, los mensajes de error de la API, las notificaciones y los estados de cuenta en PDF/CSV están disponibles en portugués de Brasil (predeterminado), inglés y español de México. En los portales elige el idioma en **Idioma**; en la app, en **Perfil y dispositivo**. La elección se guarda en la cookie `pb_locale` (en la app, en el almacenamiento seguro del dispositivo).

## Leer y generar los diagramas

Empieza por el PRD y luego por los diagramas C4 de contexto y de contenedores. Sigue el catálogo hasta los modelos detallados. Todos los diagramas tienen fuentes `.puml` editables y copias `.svg` generadas, así que leerlos no requiere una extensión de PlantUML.

```sh
make check       # Verifica referencias Markdown, trazabilidad y sintaxis PlantUML
make diagrams    # Genera todos los diagramas PlantUML en SVG
make docs        # Verifica y genera el paquete completo
make plan        # Actualiza el tablero de paquetes desde el backlog
make plan-check  # Valida dependencias, responsables y sincronización del tablero
make plan-next   # Muestra el siguiente paquete y sus condiciones de cierre
```

Requisitos previos: Python 3.10+, Java 17+, Graphviz `dot` y `make`. El primer comando de diagramas descarga el JAR fijado de PlantUML desde su versión oficial en GitHub y verifica su SHA-256. Las siguientes ejecuciones usan la caché local. Consulta la [guía de generación](docs/diagrams/README.md#rendering).

## Ejecutar localmente

El [runbook de despliegue local](docs/runbooks/local-deployment.md) describe el procedimiento completo de despliegue, verificación, operación, solución de problemas y reinicio. El [runbook de desarrollo local](docs/runbooks/local-development.md) describe el entorno de ejecución y sus límites. Usa las versiones fijadas de Rust y Node y ejecuta:

```sh
make dev-up
make migrate
make identity-setup
make dev-seed
make dev
```

El portal del cliente está en `http://127.0.0.1:4300`, el portal del personal en `http://127.0.0.1:4301` y la API pública (el gateway) en `http://127.0.0.1:4180`, con `/health/live` y `/health/ready`. Detrás de ella, `api-router` escucha en el puerto `4190`, los BFF del cliente y del personal en `4191` y `4192`, las API de los servicios de dominio en `4201`–`4207` y sus workers en `4211`–`4217`. El proveedor sintético está en `4182` y el servicio de notificaciones en `4183`. `make dev-down` conserva los volúmenes de datos del proyecto. Los proveedores reales y la activación en producción son etapas separadas.

## Repositorio remoto

El repositorio está en <https://github.com/Guaracy-Mendes/piggybank>. Clónalo con `git clone --recurse-submodules`; el submódulo `platform/library-tools` es privado, así que tu token de GitHub necesita acceso a `Guaracy-Mendes/library-tools`. Después de clonar, ejecuta una vez:

```sh
scripts/setup_git_remote.sh   # define origin, crea el .env ignorado por git (modo 0600) y conecta las credenciales de git a él
```

Coloca en `.env`, como `GITHUB_TOKEN=`, un token de GitHub de alcance limitado con **Contents: read and write** en este repositorio. Guarda los secretos reales solo en `.env` y consulta `.env.example`. Las credenciales de prueba del entorno local son valores sintéticos y públicos, no secretos.

## Convención de evidencia

- **Observado:** visible explícitamente en la imagen proporcionada.
- **Propuesto:** agregado aquí para que el producto sea accionable y verificable.
- **Por definir:** requiere una decisión de negocio o técnica nombrada antes del criterio de versión afectado.

Las insignias **L2** del diagrama significan “detalles en la arquitectura L2”, según su leyenda. No definen niveles C4 ni límites de implementación.

## Otras capacidades documentadas (en inglés)

- [Políticas de contabilidad periódica](docs/implementation/periodic-accounting-policies.md) y su [runbook](docs/runbooks/periodic-accounting-policies.md): aprobación independiente y políticas de vista previa inmutables.
- [Correcciones de fondeo controladas](docs/implementation/finance-corrections.md) y su [runbook](docs/runbooks/finance-corrections.md): reversión vinculada con aprobación independiente.
- [Base periódica nativa](docs/implementation/periodic-native-basis.md) y su [runbook](docs/runbooks/periodic-native-basis.md).
- [Entrega durable de auditoría financiera](docs/implementation/finance-audit-delivery.md) y su [runbook](docs/runbooks/finance-audit-delivery.md).
- [Divulgaciones periódicas al cliente](docs/implementation/customer-periodic-disclosures.md) y su [runbook](docs/runbooks/customer-periodic-disclosures.md).
- [Revisiones de vista previa conservadas](docs/implementation/periodic-preview-reviews.md) y su [runbook](docs/runbooks/periodic-preview-reviews.md).
