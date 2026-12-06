# Piggybank — Banco digital

**Idiomas:** [English](README.md) · Português (Brasil) · [Español (México)](README.es-MX.md)

> Tradução do [README em inglês](README.md), que continua sendo a referência. Aguarda revisão por falante nativo. Evidências de engenharia, ADRs e especificações permanecem em inglês (ADR 0003).

A [prévia de consumo e investimentos com o modelo oficial](docs/implementation/ui/ARCHITECTURE.md) amplia a base bancária essencial. Use o [roteiro local de ponta a ponta da experiência do cliente](docs/implementation/ui/LOCAL_CX_TEST.pt-BR.md) e o [registro de cobertura das 32 telas](docs/implementation/ui/SCREEN_COVERAGE.md). O [manual do usuário](docs/manual/MANUAL.pt-BR.md) explica o portal do cliente e a central de operações, tela por tela, com capturas.

Este repositório contém uma proposta de requisitos de produto, modelos C4/UML editáveis e uma aplicação local sintética em evolução, baseada na imagem *Digital Bank Logical Architecture* fornecida (mantida fora deste repositório). A [implementação atual](docs/implementation/README.md) separa as capacidades que funcionam do desenho-alvo completo.

**Base do produto:** rascunho v1.0, 2026-10-22. A imagem é a única fonte de produto fornecida. Requisitos, limites de release, interfaces, topologia de implantação e metas numéricas são propostas, salvo quando marcados explicitamente como observações da imagem. O progresso e as evidências da implementação são acompanhados à parte, no backlog.

**Arquitetura ([ADR 0003](docs/decisions/0003-microservices-architecture.md), em inglês).** A aplicação roda como sete serviços de domínio: controls, onboarding, ledger, documents, data, payments e finance. Cada um tem sua própria API, worker, papel no banco de dados, outbox e inbox. Eles ficam atrás do `gateway-service`, de dois BFFs que renderizam a primeira página no servidor antes de as SPAs React assumirem, e de um `api-router` guiado pelo contrato. O login usa OIDC por meio do `iam-service`, e os eventos trafegam no RabbitMQ ([catálogo de eventos](contracts/events/catalog.json)). Cada serviço lê apenas o próprio schema, e o ledger continua sendo a única autoridade sobre dinheiro. Portais, páginas renderizadas no servidor, o app nativo, as páginas de login e as mensagens estão disponíveis em pt-BR (padrão), inglês e es-MX. REST e eventos são os estilos de API ([ADR 0004](docs/decisions/0004-api-styles.md)). Roda em Compose ou Kubernetes.

| Documento | Finalidade |
| --- | --- |
| [Status de conclusão da implementação](docs/implementation/COMPLETION_STATUS.md) | Contagem atual de pacotes, escopo concluído, trabalho restante, validação e status de implantação |
| [Implementação atual e diagramas de execução](docs/implementation/README.md) | Escopo implementado, modelos C4/UML locais e trabalho restante explícito |
| [Plano de implementação](docs/IMPLEMENTATION_PLAN.md) | Ordem de execução, base técnica, limites local/provedor, validação e critérios de release |
| [Pacotes de trabalho](docs/implementation/WORK_PACKAGES.md) | 41 pacotes acionáveis com dependências, alocação de requisitos e condições de conclusão |
| [Requisitos de produto](docs/PRD.md) | Visão, escopo, personas, jornadas, requisitos funcionais, regras de negócio, metas de qualidade, entrega, riscos e aceite |
| [Especificação de arquitetura](docs/ARCHITECTURE.md) | Mapeamento da fonte ao alvo, responsabilidades, contratos de integração, comportamento do razão, eventos, segurança e implantação |
| [Rastreabilidade e validação](docs/TRACEABILITY.md) | Cada capacidade da fonte, grupo de requisitos, modelo e cenário de aceite ligados entre si |
| [Catálogo e galeria de diagramas](docs/diagrams/README.md) | Níveis C4 1–4, visões dinâmicas e de implantação e modelos UML detalhados, com prévias SVG |
| [Runbook dos serviços de domínio](docs/runbooks/microservices.md) (em inglês) | Os sete serviços: dados próprios, portas, eventos e filas, verificações de saúde, sintomas e ações, implantação e simulações de resiliência por serviço |
| [Runbook de Kubernetes](docs/runbooks/kubernetes.md) (em inglês) | Cluster kind local no Podman e o overlay Kustomize de nuvem: workloads, políticas de rede, serviços de plataforma, implantação e verificações |
| [Pacotes de implantação GCP e AWS](docs/deployment/README.md) | Runbooks de nuvem passo a passo, Terraform, contêineres, túneis de operador e backup/restauração |
| [Registro de validação](docs/VALIDATION.md) | Verificações realmente feitas neste pacote de documentação e seus limites |

A imagem de origem credita **AlphaMille / Victor Yaromin** como fonte e **Simon Koci** pelo visual. Esses créditos descrevem a imagem fornecida; não são um endosso desta especificação proposta.

Os pacotes WP-01–WP-24 estão concluídos dentro do escopo local sintético documentado. A [evidência de conclusão do WP-24 essencial](docs/implementation/evidence/WP-24-complete.md) e a [decisão de escopo](docs/implementation/wp24-essential-scope.md) registram o ciclo financeiro e os adiamentos deliberados. O R1 completo e a qualificação para produção continuam pendentes.

## Idiomas da aplicação

Os portais do cliente e da equipe, o app nativo, as páginas de login do emissor, as mensagens de erro da API, as notificações e os extratos em PDF/CSV estão disponíveis em português do Brasil (padrão), inglês e espanhol do México. Nos portais, escolha o idioma em **Idioma**; no app, em **Perfil e dispositivo**. A escolha fica salva no cookie `pb_locale` (no app, no armazenamento seguro do dispositivo).

## Ler e gerar os diagramas

Comece pelo PRD e depois pelos diagramas C4 de contexto e de contêineres. Siga o catálogo até os modelos detalhados. Todos os diagramas têm fontes `.puml` editáveis e cópias `.svg` geradas, então a leitura não exige extensão PlantUML.

```sh
make check       # Verifica referências Markdown, rastreabilidade e sintaxe PlantUML
make diagrams    # Gera todos os diagramas PlantUML em SVG
make docs        # Verifica e gera o pacote completo
make plan        # Atualiza o quadro de pacotes a partir do backlog
make plan-check  # Valida dependências, responsáveis e sincronização do quadro
make plan-next   # Mostra o próximo pacote e suas condições de conclusão
```

Pré-requisitos: Python 3.10+, Java 17+, Graphviz `dot` e `make`. O primeiro comando de diagramas baixa o JAR fixado do PlantUML da release oficial no GitHub e confere o SHA-256. As execuções seguintes usam o cache local. Consulte o [guia de geração](docs/diagrams/README.md#rendering).

## Executar localmente

O [runbook de implantação local](docs/runbooks/local-deployment.md) traz o procedimento completo de implantação, verificação, operação, solução de problemas e reinicialização. O [runbook de desenvolvimento local](docs/runbooks/local-development.md) descreve o ambiente de execução e seus limites. Use as versões fixadas de Rust e Node e execute:

```sh
make dev-up
make migrate
make identity-setup
make dev-seed
make dev
```

O portal do cliente fica em `http://127.0.0.1:4300`, o portal da equipe em `http://127.0.0.1:4301` e a API pública (o gateway) em `http://127.0.0.1:4180`, com `/health/live` e `/health/ready`. Atrás dela, o `api-router` escuta na porta `4190`, os BFFs do cliente e da equipe em `4191` e `4192`, as APIs dos serviços de domínio em `4201`–`4207` e seus workers em `4211`–`4217`. O provedor sintético fica em `4182` e o serviço de notificações em `4183`. `make dev-down` mantém os volumes de dados do projeto. Provedores reais e a ativação em produção são etapas separadas.

## Repositório remoto

O repositório fica em <https://github.com/Guaracy-Mendes/piggybank>. Clone com `git clone --recurse-submodules`; o submódulo `platform/library-tools` é privado, então seu token do GitHub precisa de acesso a `Guaracy-Mendes/library-tools`. Depois de clonar, execute uma vez:

```sh
scripts/setup_git_remote.sh   # define origin, cria o .env ignorado pelo git (modo 0600) e liga as credenciais do git a ele
```

Coloque em `.env`, como `GITHUB_TOKEN=`, um token do GitHub de escopo restrito com **Contents: read and write** neste repositório. Guarde segredos reais somente no `.env` e veja o `.env.example`. As credenciais de fixture do ambiente local são valores de teste sintéticos e públicos, não segredos.

## Convenção de evidências

- **Observado:** visível explicitamente na imagem fornecida.
- **Proposto:** acrescentado aqui para tornar o produto acionável e testável.
- **A definir:** precisa de uma decisão de negócio ou técnica nomeada antes do critério de release afetado.

Os selos **L2** do diagrama significam “detalhes na arquitetura L2”, segundo a legenda. Eles não definem níveis C4 nem limites de implementação.

## Outras capacidades documentadas (em inglês)

- [Políticas de contabilidade periódica](docs/implementation/periodic-accounting-policies.md) e seu [runbook](docs/runbooks/periodic-accounting-policies.md): aprovação independente e políticas de prévia imutáveis.
- [Correções de aportes controladas](docs/implementation/finance-corrections.md) e seu [runbook](docs/runbooks/finance-corrections.md): estorno vinculado com aprovação independente.
- [Base periódica nativa](docs/implementation/periodic-native-basis.md) e seu [runbook](docs/runbooks/periodic-native-basis.md).
- [Entrega durável de auditoria financeira](docs/implementation/finance-audit-delivery.md) e seu [runbook](docs/runbooks/finance-audit-delivery.md).
- [Divulgações periódicas ao cliente](docs/implementation/customer-periodic-disclosures.md) e seu [runbook](docs/runbooks/customer-periodic-disclosures.md).
- [Revisões de prévia guardadas](docs/implementation/periodic-preview-reviews.md) e seu [runbook](docs/runbooks/periodic-preview-reviews.md).
