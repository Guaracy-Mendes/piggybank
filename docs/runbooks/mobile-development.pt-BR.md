# Runbook de desenvolvimento do app nativo

**Idiomas:** [English](mobile-development.md) · Português (Brasil) · [Español (México)](mobile-development.es-MX.md)

> Tradução do [runbook em inglês](mobile-development.md), que continua sendo a referência. Aguarda revisão por falante nativo.

Este runbook cobre o WP-27, [banco no celular nativo](../implementation/native-mobile.md). O app fica em `apps/mobile`: Expo SDK 54, React Native 0.81 e React 19.1. Ele tem seu próprio lockfile, isolado dos workspaces web, e usa o mesmo contrato de API gerado (`packages/api-client`). TST não tem valor monetário; use apenas as identidades sintéticas.

O app abre no idioma salvo, depois no idioma do dispositivo e, por fim, em português do Brasil. Troque em **Perfil e dispositivo → Idioma**. O idioma vai para a API como `Accept-Language` e para a página de login do emissor como `ui_locales`.

## 1. Pré-requisitos

| Item | Requisito |
| --- | --- |
| Node | `.node-version` (24.15.0). `scripts/mobile.sh` seleciona essa versão no nvm. |
| JDK | Os módulos Expo exigem Java 17, e o GraalVM é recusado porque seu `jlink` quebra a transformação de imagem JDK do Android. Use um JDK 17 padrão via `BANK_JAVA_HOME`. Por padrão, `scripts/mobile.sh` usa `.cache/jdk-17`: Eclipse Temurin `jdk-17.0.16+8` (`OpenJDK17U-jdk_x64_linux_hotspot_17.0.16_8.tar.gz`, SHA-256 `166774efcf0f722f2ee18eba0039de2d685b350ee14d7b69e6f83437dafd2af1`), extraído com `--strip-components=1`. A detecção e o download automáticos do Gradle estão desligados, então só esse JDK é usado. |
| Android SDK | Plataforma 36 e build-tools 36.1 em `$ANDROID_HOME` (padrão `~/Android/Sdk`). O Gradle baixa o NDK e o CMake de que o React Native precisa no primeiro build. |
| Emulador | Um AVD x86_64 com KVM. Padrão `Pixel_9_Pro_XL`; troque com `BANK_AVD`. |
| iOS | Não é possível gerar no Linux. Um build iOS e as evidências em dispositivo exigem macOS com Xcode e continuam **pendentes**. |
| Serviços locais | Emissor, banco de dados e broker em execução (`make dev-up`, `make identity-setup`). O emissor precisa do cliente PKCE público `bank-mobile` com redirecionamento `piggybank://auth/callback`. `scripts/identity.py` o cria. |

## 2. Instalar, verificar tipos e gerar

```sh
scripts/mobile.sh install      # npm ci apenas em apps/mobile
scripts/mobile.sh check        # TypeScript estrito contra os tipos OpenAPI gerados
scripts/mobile.sh build        # expo prebuild + APK de release via Gradle (x86_64; use BANK_ANDROID_ABI para outras)
```

O APK de release fica em `apps/mobile/android/app/build/outputs/apk/release/app-release.apk`. Ele embute o JavaScript e é assinado com a chave de debug local, então não é um build de loja. `android/` é gerado e ignorado pelo git; `scripts/mobile.sh build` o recria.

## 3. Executar no emulador

1. Inicie o AVD (`~/Android/Sdk/emulator/emulator -avd Pixel_9_Pro_XL`) ou deixe `tests/mobile/device.py` iniciá-lo sem interface.
2. Inicie a API, o worker e o provedor: a prévia local (`python3 scripts/local_cx.py start`) ou `make dev`.
3. Mapeie as portas de loopback para o dispositivo. Assim, a URL do emissor coincide com o emissor registrado nos tokens, e o tráfego sem TLS fica restrito ao loopback:
   ```sh
   adb reverse tcp:4180 tcp:4180
   adb reverse tcp:18280 tcp:18280
   adb install -r apps/mobile/android/app/build/outputs/apk/release/app-release.apk
   ```
4. Abra o **Piggybank** e escolha **Entrar**. O login do emissor abre numa aba do navegador do sistema. Depois da senha, o Android volta ao app por `piggybank://auth/callback`.

## 4. Comportamentos de segurança a verificar

| Área | Comportamento esperado |
| --- | --- |
| Tokens | Tokens de acesso (30 s) ficam só na memória. O refresh token rotativo fica apenas no armazenamento seguro protegido pelo Keystore (`WHEN_UNLOCKED_THIS_DEVICE_ONLY`), e o backup está desligado. Reutilizar um refresh token antigo faz o emissor revogar toda a cadeia. |
| Pagamentos | Todo pagamento exige um login novo no emissor. O app pede o nonce de desafio do servidor (`POST /api/v1/approvals/{challengeId}/native-step-up`), entra com `prompt=login`, `max_age=0` e esse nonce, e envia o ID token para `.../native-proof`. Sessões de navegador não podem usar esse caminho. |
| Interrupções | Uma solicitação de pagamento é salva (chave de idempotência e cotação) antes do envio. Depois de uma falha, encerramento ou tempo esgotado, o app reenvia a mesma chave ou lê o pagamento salvo. Ele nunca cria um substituto. No modo offline os comandos ficam desativados e nada entra em fila. |
| Segundo plano | Quando o app sai do primeiro plano, uma capa esconde os saldos no seletor de apps. Na volta, a sessão é renovada e cada tela relê o servidor. |
| Sair | **Sair** revoga o refresh token no emissor. **Remover este dispositivo** também apaga as solicitações pendentes salvas. Os dois apagam as credenciais locais. |

## 5. Verificações automatizadas

```sh
make test-mobile-api   # PKCE nativo, API com bearer, step-up, recuperação de interrupção, rotação de refresh, revogação
make test-mobile       # mais o build de release e a jornada no emulador Android (tests/mobile/device.py)
```

`tests/mobile/device.py` salva capturas de tela em `.local/mobile/`. Defina `BANK_KEEP_EMULATOR=1` para deixar o emulador em execução.

As suítes iniciam o ambiente isolado de navegador nas portas 4180–4301, então pare a prévia antes (`python3 scripts/local_cx.py stop`). As suítes que compartilham o banco de dados rodam uma de cada vez.
