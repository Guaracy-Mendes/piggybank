# Runbook de desarrollo de la app nativa

**Idiomas:** [English](mobile-development.md) · [Português (Brasil)](mobile-development.pt-BR.md) · Español (México)

> Traducción del [runbook en inglés](mobile-development.md), que sigue siendo la referencia. Pendiente de revisión por un hablante nativo.

Este runbook cubre el WP-27, [banca móvil nativa](../implementation/native-mobile.md). La app está en `apps/mobile`: Expo SDK 54, React Native 0.81 y React 19.1. Tiene su propio lockfile, aislado de los workspaces web, y usa el mismo contrato de API generado (`packages/api-client`). TST no tiene valor monetario; usa solo las identidades sintéticas.

La app abre en el idioma guardado, luego en el idioma del dispositivo y, por último, en portugués de Brasil. Cámbialo en **Perfil y dispositivo → Idioma**. El idioma se envía a la API como `Accept-Language` y a la página de inicio de sesión del emisor como `ui_locales`.

## 1. Requisitos previos

| Elemento | Requisito |
| --- | --- |
| Node | `.node-version` (24.15.0). `scripts/mobile.sh` selecciona esa versión desde nvm. |
| JDK | Los módulos de Expo requieren Java 17, y GraalVM se rechaza porque su `jlink` rompe la transformación de imagen JDK de Android. Usa un JDK 17 estándar mediante `BANK_JAVA_HOME`. De forma predeterminada, `scripts/mobile.sh` usa `.cache/jdk-17`: Eclipse Temurin `jdk-17.0.16+8` (`OpenJDK17U-jdk_x64_linux_hotspot_17.0.16_8.tar.gz`, SHA-256 `166774efcf0f722f2ee18eba0039de2d685b350ee14d7b69e6f83437dafd2af1`), extraído con `--strip-components=1`. La detección y descarga automáticas de Gradle están desactivadas, así que solo se usa ese JDK. |
| Android SDK | Plataforma 36 y build-tools 36.1 en `$ANDROID_HOME` (predeterminado `~/Android/Sdk`). Gradle descarga el NDK y CMake que React Native necesita en la primera compilación. |
| Emulador | Un AVD x86_64 con KVM. Predeterminado `Pixel_9_Pro_XL`; cámbialo con `BANK_AVD`. |
| iOS | No se puede compilar en Linux. Una compilación iOS y la evidencia en dispositivo requieren macOS con Xcode y siguen **pendientes**. |
| Servicios locales | Emisor, base de datos y broker en ejecución (`make dev-up`, `make identity-setup`). El emisor necesita el cliente PKCE público `bank-mobile` con redirección `piggybank://auth/callback`. `scripts/identity.py` lo crea. |

## 2. Instalar, verificar tipos y compilar

```sh
scripts/mobile.sh install      # npm ci solo en apps/mobile
scripts/mobile.sh check        # TypeScript estricto contra los tipos OpenAPI generados
scripts/mobile.sh build        # expo prebuild + APK de release con Gradle (x86_64; usa BANK_ANDROID_ABI para otras)
```

El APK de release queda en `apps/mobile/android/app/build/outputs/apk/release/app-release.apk`. Incluye el JavaScript y está firmado con la clave de depuración local, así que no es una compilación para tienda. `android/` se genera y git lo ignora; `scripts/mobile.sh build` lo vuelve a crear.

## 3. Ejecutar en el emulador

1. Inicia el AVD (`~/Android/Sdk/emulator/emulator -avd Pixel_9_Pro_XL`) o deja que `tests/mobile/device.py` lo inicie sin interfaz.
2. Inicia la API, el worker y el proveedor: la vista previa local (`python3 scripts/local_cx.py start`) o `make dev`.
3. Mapea los puertos de loopback al dispositivo. Así la URL del emisor coincide con el emisor registrado en los tokens y el tráfico sin TLS queda limitado al loopback:
   ```sh
   adb reverse tcp:4180 tcp:4180
   adb reverse tcp:18280 tcp:18280
   adb install -r apps/mobile/android/app/build/outputs/apk/release/app-release.apk
   ```
4. Abre **Piggybank** y elige **Iniciar sesión**. El inicio de sesión del emisor se abre en una pestaña del navegador del sistema. Después de la contraseña, Android regresa a la app mediante `piggybank://auth/callback`.

## 4. Comportamiento de seguridad por verificar

| Área | Comportamiento esperado |
| --- | --- |
| Tokens | Los tokens de acceso (30 s) se quedan en memoria. El refresh token rotativo se guarda solo en el almacenamiento seguro respaldado por Keystore (`WHEN_UNLOCKED_THIS_DEVICE_ONLY`) y el respaldo está desactivado. Reutilizar un refresh token anterior hace que el emisor revoque toda la cadena. |
| Pagos | Cada pago requiere un nuevo inicio de sesión en el emisor. La app pide el nonce de desafío del servidor (`POST /api/v1/approvals/{challengeId}/native-step-up`), inicia sesión con `prompt=login`, `max_age=0` y ese nonce, y envía el ID token a `.../native-proof`. Las sesiones de navegador no pueden usar esta ruta. |
| Interrupciones | Una solicitud de pago se guarda (clave de idempotencia y cotización) antes de enviarse. Después de una falla, cierre forzado o tiempo agotado, la app reenvía la misma clave o lee el pago guardado. Nunca crea uno de reemplazo. Sin conexión, los comandos se desactivan y nada queda en cola. |
| Segundo plano | Cuando la app sale del primer plano, una cubierta oculta los saldos en el selector de apps. Al volver, la sesión se renueva y cada pantalla vuelve a leer el servidor. |
| Cerrar sesión | **Cerrar sesión** revoca el refresh token en el emisor. **Quitar este dispositivo** también borra las solicitudes pendientes guardadas. Ambos borran las credenciales locales. |

## 5. Verificaciones automatizadas

```sh
make test-mobile-api   # PKCE nativo, API con bearer, step-up, recuperación de interrupciones, rotación de refresh, revocación
make test-mobile       # además, la compilación de release y el recorrido en el emulador Android (tests/mobile/device.py)
```

`tests/mobile/device.py` guarda capturas de pantalla en `.local/mobile/`. Define `BANK_KEEP_EMULATOR=1` para dejar el emulador en ejecución.

Las suites inician el entorno aislado de navegador en los puertos 4180–4301, así que detén antes la vista previa (`python3 scripts/local_cx.py stop`). Las suites que comparten la base de datos se ejecutan una a la vez.
