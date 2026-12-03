# Teste local de ponta a ponta da experiência do cliente

**Idiomas:** [English](LOCAL_CX_TEST.md) · Português (Brasil) · [Español (México)](LOCAL_CX_TEST.es-MX.md)

> Tradução do [roteiro em inglês](LOCAL_CX_TEST.md), que continua sendo a referência. Aguarda revisão por falante nativo. Os nomes em negrito são os rótulos que o portal mostra em português; troque o idioma em **Idioma**, no topo da página, para seguir o roteiro em outro idioma.

Esta prévia executa o código atual com a linguagem visual HTML oficial e capacidades sintéticas nativas de consumo e investimento. Ela é separada da release de nuvem selada do schema 56. TST, cartões, vínculos bancários, preços de ativos, títulos e eventos corporativos são simulados; use somente dados de identidade sintéticos.

## Iniciar ou retomar

Na raiz do repositório:

```sh
make dev-up
make identity-setup
python3 scripts/local_cx.py prepare
python3 scripts/local_cx.py start
```

`prepare` compila as aplicações Rust, aplica as migrações e cria o plano de contas v3 com aprovação independente, sem substituir v1/v2 nem registros financeiros existentes. `start` controla apenas os próprios processos da prévia e recusa portas ocupadas. Ele continua rodando depois que o terminal é fechado. Portal do cliente: <http://127.0.0.1:4300>. Equipe: <http://127.0.0.1:4301>. Use sempre `127.0.0.1`, porque os redirecionamentos do emissor e os cookies estão configurados para esse host.

Contas de cliente: `alice` ou `bob`, senha `Synthetic-Local-123!`. Contas da equipe: `reviewer`, `approver`, `security`, com a mesma senha local. Essas credenciais valem apenas para a configuração sintética local do emissor.

Se uma conta já estiver ativa, reutilize-a. Caso contrário, entre, escolha **Abrir uma conta**, salve um perfil sintético e um contato `example.invalid`, anexe o texto de evidência sintético, aceite os termos e envie. O worker local conclui as verificações sintéticas. Cadastro, envio de SMS/e-mail, biometria física e qualificação de um provedor real de KYC são capacidades pendentes; as contas de fixture do emissor já estão prontas para este teste.

## Jornada passo a passo

1. Abra **Visão geral**. Confira a saudação, o patrimônio pessoal total, os cofres pessoais, a alocação de investimentos e a atividade recente. Alterne a visibilidade do patrimônio. Cofres compartilhados ficam fora do patrimônio pessoal, porque a implementação não inventa percentuais de propriedade.
2. Abra **Cartões e carteira**. Em **Vincular um banco simulado**, informe `Local Evaluation Bank`, apelido `Test funds` e os últimos quatro dígitos `1234`. Conecte. No cartão do banco conectado, escolha sua conta e adicione `500.00` TST. Revise o depósito exato, escolha **Confirmar identidade para autorizar**, entre novamente no emissor e depois em **Enviar instrução aprovada**. O resultado esperado é `Lançado` com um ID de lote nativo. O simulador tem um limite vitalício de TST 1.000 por pessoa somando todos os vínculos; abrir outro vínculo não zera esse limite.
3. Abra **Poupança e cofres → + Novo cofre**. Dê o nome `Rainy Day`, meta `500.00`, opcionalmente uma data, e crie. Adicione `50.00` a partir da conta bancária com saldo. Confira o saldo, o progresso da meta e o razão do cofre. Bloqueie o cofre e confira que o saque é recusado; desbloqueie antes de um saque válido.
4. Crie um cartão virtual em **Cartões e carteira**. Confira que congelar o cartão impede compras e que descongelar as libera de novo. Mostrar o token sintético exige uma nova aprovação no emissor; ele não devolve um PAN/CVV real.
5. Abra **Poupança e cofres** e configure arredondamentos para esse cartão e esse cofre, multiplicador `1×`, limite semanal `10.00`. Revise e autorize no emissor. Volte a **Cartões e carteira**, informe o estabelecimento `Local Coffee`, categoria `Dining`, compra de `7.50`, e revise/autorize. Espere a poupança nativa separada de `0.50`, sujeita ao saldo disponível e ao limite; o painel de arredondamentos mostra os totais dos últimos 30 dias e de todo o período. Uma poupança que falha nunca desfaz uma compra concluída.
6. Abra **Gastos e análises**. Confira o total gasto no mês, a divisão por categoria e os principais estabelecimentos. Em **Orçamentos**, defina Dining como `20.00` e escolha acúmulo e um limite de alerta. Em **Atividade**, pesquise/filtre e abra a compra. Altere a categoria/nota ou anexe um comprovante PNG/JPEG/PDF de até 32 KiB. Os fatos do razão financeiro continuam imutáveis.
7. Abra **Investimentos**, aceite explicitamente os termos sintéticos da corretora e abra a conta. Deposite `200.00` a partir do seu banco. Selecione Apple (`AAPL`), escolha comprar, informe `25.00` e revise a quantidade fracionária exata, o limite de preço aprovado e a tarifa. Autentique-se de novo no emissor e envie. O status `Executada` só aparece com um lote de execução nativo, as unidades reais e o valor executado. A avaliação pode diferir em uma unidade mínima do custo lançado; todos os cálculos usam unidades mínimas exatas e micro-ações.
8. Abra o mesmo ativo e configure uma ordem **Limite** abaixo do preço de fixture, por exemplo `1.00` TST por ação. Uma ordem de compra válida fica `Aberto`, reserva apenas o valor aprovado e não tem comprovante de execução. Cancele-a em **Ordens recentes e abertas** e confira que o poder de compra volta uma única vez. Uma ordem executada não pode ser cancelada.
9. Abra **Investimentos automáticos**. Crie uma instrução recorrente de `5.00` (POUPAR ou INVESTIR) com a data UTC de hoje, revise os termos completos e aprove no emissor. O worker confere a titularidade atual e o consentimento guardado, lança no máximo um efeito por agendamento/data e avança a próxima data. Use pausar/retomar/cancelar para ver os estados. Escolha **Editar instrução** para mudar o valor, a frequência ou a próxima data; a mudança exige uma nova aprovação no emissor, mantém o estado pausado/ativo e deixa a versão anterior como `Substituída` em **Mostrar versões anteriores e agendamentos cancelados**. Abra **Comprovantes de execução** para ver as cinco execuções nativas mais recentes e confira o compromisso mensal e os totais executados.
10. Adicione um ativo em **Acompanhamento e rendimentos** e defina um alerta de preço sintético. O reinvestimento de dividendos (DRIP) exige uma autorização própria no emissor. Dividendos só são creditados para um evento declarado e para as posições reais na data de registro; os próximos eventos corporativos de fixture ocorrem no mês UTC seguinte. Nenhum dividendo ou retorno passado é inventado.
11. Abra **Preferências e API**. Salve a aparência clara/escura/do sistema e as metas. Crie um token de leitura com escopo, com aprovação no emissor; copie-o uma única vez e depois revogue-o. Um token revogado ou usado em outro escopo recebe `401`. Tokens nunca autorizam pagamentos nem negociações.
12. Volte à **Visão geral**. Depois dos depósitos no cofre, o cabeçalho mostra o link de sequência `Poupador de 1 dia` e o destaque mostra a variação desde o início do mês UTC; **Patrimônio por mês** lista os últimos seis inícios de mês e hoje. Oculte o patrimônio e confira que a variação também fica oculta. Abra o link de sequência (ou **Poupança e cofres → Ver sequências e conquistas →**): o mapa de calor marca hoje, **Primeiro depósito** aparece desbloqueado com a data de hoje e os selos bloqueados mostram o progresso. Escolha **Criar cartão de marco**; a prévia mostra apenas o selo e a data. Use **Salvar imagem** (ou **Compartilhar cartão**, quando o navegador permite compartilhar arquivos). O cartão **Juros e divulgações** na Central de poupança mostra os juros de todo o período somente a partir de lançamentos periódicos reais.
13. Abra **Extratos e documentos**. O mês UTC atual aparece como *Disponível após o fechamento do mês*; meses fechados aparecem como *Pronto para gerar* ou com uma versão existente. Escolha **Gerar extrato** e depois **Ver**: saldo inicial + entradas − saídas = saldo final, com o SHA-256 do conteúdo. **Baixar PDF** usa um link novo de uso único que expira em dois minutos; o PDF sai no idioma escolhido. Envie uma solicitação de dados (cópia, correção ou exclusão) e confira que aparece *Em análise*. Como `reviewer` da equipe, abra **Registros e retenção**, informe o identificador da conta, aplique uma retenção legal, tente **Solicitar descarte** (recusado: retenção) e processe a solicitação; como `approver`, libere a retenção. O [runbook de registros](../../runbooks/statements-retention.md) (em inglês) traz cada passo. O relatório de atividade personalizado (CSV, JSON ou PDF) continua em **Preferências e API**.
14. Abra **Notificações**, filtre por categoria ou por não lidas e marque uma ou todas como lidas. Em **Mensagens**, o extrato que você gerou produz uma mensagem segura (sem valores), escrita no idioma escolhido. Desligue **Atividade de pagamentos** em **Preferências de mensagens**; os avisos de segurança e de extrato continuam ligados. Na equipe, **Monitor de operações** mostra um retrato fixo, alertas de qualidade de dados, alertas de monitoramento e a entrega de mensagens (veja o [runbook de reprocessamento de eventos](../../runbooks/event-replay.md)). Confira que a ajuda/suporte e os links de divulgação da conta continuam acessíveis.
15. Abra **Perfil e segurança**: **Sair de todos os lugares** revoga todas as sessões, inclusive a do app nativo, e envia um aviso de segurança. A equipe usa **Segurança** para recuperação, revisões de acesso e achados (veja o [runbook de incidentes](../../runbooks/security-incident.md)).
16. Para o app nativo, siga o [runbook de desenvolvimento mobile](../../runbooks/mobile-development.pt-BR.md) (emulador Android; iOS pendente).
17. Repita a navegação principal no modo responsivo do navegador em **390×844** ou **375×812**. Confira as cinco abas inferiores (**Início**, **Poupar**, **Gastar**, **Investir**, **Perfil**), formulários, gráficos, rolagem horizontal de tabelas, foco do teclado e aparência clara/escura. Um celular em outra máquina não consegue usar a URL de loopback; use este navegador local ou uma prévia remota segura configurada explicitamente.

## Recuperação e limites esperados

- Mantenha a aba de aprovação na mesma origem `127.0.0.1`. Se a aprovação de três minutos expirar, obtenha uma nova revisão; trocar a chave da solicitação não reaproveita uma autorização concluída.
- Comandos nativos mantêm a chave original da solicitação entre tentativas. Repetir a mesma chave com a mesma entrada devolve o comprovante original; uma entrada diferente com essa chave é recusada.
- Ordens abertas, bloqueios, saldos de cofres, tokens, notificações e agendamentos sobrevivem a um reinício da prévia. Esta prévia nunca apaga o banco de dados persistente.
- Os preços são fixtures sintéticas observadas, não um feed de mercado ao vivo. Os gráficos mostram apenas as observações guardadas. Benchmarks, pesquisa de analistas, títulos reais, autenticação física do dispositivo e as metas de latência/FPS do PRD não são certificados por esta prévia local.
- O banco de dados local atual está no schema 83; veja o [runbook de implantação local](../../runbooks/local-deployment.md) (em inglês) para atualizações. Imagens históricas seladas do schema 56 exigem um banco compatível separado; não há downgrade automático de schema.
- Contas salvas são lembretes e pedidos de cancelamento. Elas não afirmam pagamento ao estabelecimento nem confirmação de cancelamento. Pedidos de pagamento recebidos nunca movimentam dinheiro sem o fluxo de pagamento revisado.

```sh
python3 scripts/local_cx.py status
python3 scripts/local_cx.py stop
python3 scripts/local_cx.py start
```

Apenas os processos da própria prévia são parados. PostgreSQL, Keycloak, RabbitMQ, seus dados e aplicações não relacionadas continuam intactos. Logs: `.local/cx-runtime.log`. Pare a prévia antes das suítes automatizadas de navegador, porque elas usam um banco isolado e as mesmas portas de loopback.
