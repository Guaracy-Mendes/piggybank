# Manual do usuário — Piggybank

**Versão:** 2026-12-06 · **Idioma:** Português (Brasil)

> Manual escrito em português do Brasil. Aguarda revisão por falante nativo, como as demais traduções do projeto. As telas foram capturadas automaticamente do ambiente local com o comando `make manual-screenshots`. Para atualizar as imagens depois de uma mudança na interface, rode o comando de novo.

> **Ambiente de demonstração.** O Piggybank é um banco digital **sintético**. Todo valor aparece em **TST**, uma moeda de teste **sem valor monetário**. Nenhuma conta, pagamento, investimento ou juro é real. Use apenas os usuários de teste descritos abaixo e endereços `example.invalid`.

## Sumário

1. [Antes de começar](#1-antes-de-começar)
2. [Entrar no portal do cliente](#2-entrar-no-portal-do-cliente)
3. [Abrir sua primeira conta](#3-abrir-sua-primeira-conta)
4. [Visão geral](#4-visão-geral)
5. [Poupança e cofres](#5-poupança-e-cofres)
6. [Gastos e análises](#6-gastos-e-análises)
7. [Investimentos](#7-investimentos)
8. [Revisar e autorizar uma instrução](#8-revisar-e-autorizar-uma-instrução)
9. [Cartões e carteira](#9-cartões-e-carteira)
10. [Contas](#10-contas)
11. [Pagamentos](#11-pagamentos)
12. [Extratos e documentos](#12-extratos-e-documentos)
13. [Solicitações](#13-solicitações)
14. [Perfil e segurança](#14-perfil-e-segurança)
15. [Aplicativos conectados e compartilhamento](#15-aplicativos-conectados-e-compartilhamento)
16. [Preferências e API](#16-preferências-e-api)
17. [Notificações](#17-notificações)
18. [Ajuda e suporte](#18-ajuda-e-suporte)
19. [Usar no celular](#19-usar-no-celular)
20. [Central de operações (equipe)](#20-central-de-operações-equipe)
21. [Dúvidas frequentes](#21-dúvidas-frequentes)

---

## 1. Antes de começar

### Endereços

Com o ambiente local em execução (`make dev-up`; veja o [roteiro de implantação local](../runbooks/local-deployment.md), em inglês):

| Portal | Endereço | Para quem |
| --- | --- | --- |
| Portal do cliente | `http://127.0.0.1:4300` | Clientes |
| Central de operações | `http://127.0.0.1:4301` | Equipe do banco |

### Usuários de teste

Todos os usuários usam a senha `Synthetic-Local-123!`. Ela é pública e serve apenas para este ambiente sintético. Nunca a reutilize em outro lugar.

| Usuário | Portal | Papel |
| --- | --- | --- |
| `alice` | Cliente | Cliente |
| `bob` | Cliente | Cliente (útil para testar pagamentos e compartilhamento entre duas pessoas) |
| `reviewer` | Operações | Executor: propõe e executa tarefas operacionais |
| `approver` | Operações | Aprovador independente: aprova o que outra pessoa propôs |
| `security` | Operações | Administração de acessos, segurança e parceiros |

### Idioma

O português do Brasil é o idioma padrão. Para trocar, use o seletor de idioma no topo de qualquer página. As opções são **Português (Brasil)**, **English** e **Español (México)**. A escolha fica guardada no navegador e vale também para a página de login.

### Como ler valores

- Valores aparecem no formato brasileiro, por exemplo **TST 1.234,56**.
- Ao digitar um valor, use vírgula ou ponto como separador decimal (`150,00` ou `150.00`), com no máximo duas casas decimais e sem separador de milhar.
- Datas de períodos e extratos seguem o calendário UTC, como indicado em cada tela.

---

## 2. Entrar no portal do cliente

1. Abra `http://127.0.0.1:4300`. A página inicial apresenta o banco e o aviso de demonstração sintética.

   ![Página inicial do portal do cliente](imagens/01-cliente-boas-vindas.png)

2. Clique em **Entrar**. Você é levado à página de login do emissor de identidade.
3. Informe o **nome de usuário** (por exemplo, `alice`) e a **senha**, e clique em **Entrar**.

   ![Página de login](imagens/02-cliente-login.png)

4. Depois do login, você volta ao portal já identificado.

Para **criar um usuário novo**, escolha **Cadastre-se** na página de login. A senha precisa ter pelo menos 8 caracteres, com uma letra maiúscula e um símbolo. Também é preciso aceitar os termos da demonstração.

Para **sair**, use o ícone de saída no canto superior direito.

---

## 3. Abrir sua primeira conta

No primeiro acesso, a visão geral convida você a abrir uma conta.

![Primeiro acesso, ainda sem conta](imagens/03-cliente-primeiro-acesso.png)

1. Clique em **Abrir uma conta**. A solicitação é criada e salva na hora, então você pode parar e continuar em outra sessão.
2. Preencha **Seus dados** (nome completo, data de nascimento e um e-mail `example.invalid`), marque o consentimento e clique em **Salvar dados**.
3. Em **Comprovante de identidade**, descreva ou cole um comprovante sintético (ou escolha um arquivo de texto) e clique em **Anexar comprovante**.
4. Em **Termos da sua conta**, leia os termos, marque **Li e aceito…** e clique em **Aceitar termos**.
5. Clique em **Enviar solicitação**.

![Formulário de abertura de conta](imagens/04-cliente-abrir-conta.png)

O quadro **Sua solicitação**, à direita, marca cada etapa concluída: dados salvos, comprovante anexado, termos atuais aceitos e conta pronta. A análise é automática neste ambiente, e a conta costuma ficar **Ativa** em poucos segundos. A solicitação expira na data indicada no quadro se não for enviada.

> O nome do produto e o texto dos termos vêm do catálogo do servidor e, por enquanto, aparecem em inglês.

---

## 4. Visão geral

A **Visão geral** reúne seu patrimônio sintético em um só lugar.

![Visão geral](imagens/10-inicio.png)

- **Patrimônio pessoal total:** soma do banco, dos seus cofres pessoais e dos investimentos. Os atalhos levam a **Adicionar dinheiro**, **Enviar dinheiro** e **Criar um cofre**.
- **Sua alocação:** quanto do total está em cada lugar.
- **Poupe para o que importa:** seus cofres e o progresso de cada meta.
- **Gastos deste mês:** entradas e gastos do mês corrente.
- **Patrimônio por mês:** a evolução nos últimos seis meses. Como inclui os aportes, não é uma medida de rentabilidade.
- **Atividade recente:** os últimos lançamentos. **Ver todas as transações** abre a lista completa.
- **Ocultar patrimônio** esconde os valores da tela, o que é útil em lugares públicos.

O menu lateral dá acesso a todas as seções descritas a seguir. A barra superior mostra onde você está, o sino de **notificações**, o seletor de idioma e o botão de sair.

---

## 5. Poupança e cofres

Um **cofre** é uma reserva com nome e meta, separada do saldo da conta.

![Central de poupança](imagens/13-poupar.png)

### Criar um cofre

1. Em **Poupança e cofres**, clique em **+ Novo cofre**.
2. Informe o **Nome do cofre**, o **Valor da meta (TST)** e, se quiser, um ícone e uma data-alvo.
3. Clique em **Criar cofre**.

![Criar um cofre](imagens/11-poupar-novo-cofre.png)

### Guardar dinheiro no cofre

Na página do cofre, informe o **Valor (TST)** e clique em **Enviar transferência do cofre**. O saldo e a barra de progresso são atualizados quando a transferência é lançada.

![Página de um cofre](imagens/12-poupar-cofre.png)

### Poupança automática

Ainda na central de poupança:

- **Troco que vira grandes possibilidades:** arredonda cada compra com cartão e guarda a diferença em um cofre, com multiplicador e limite semanal. Clique em **Revisar configurações de arredondamento** para salvar.
- **Regras de poupança por estabelecimento:** guarda um valor fixo sempre que você comprar em um estabelecimento ou categoria, até um limite semanal. Clique em **Revisar regra de poupança** para salvar.

Uma poupança automática que falhar nunca desfaz a compra.

### Juros e bônus

Em **Juros, bônus e indicações**, veja a taxa sintética dos cofres, os bônus e o programa de indicação. Para começar a render, aceite os termos e clique em **Participar e começar a render**.

![Juros e bônus](imagens/13a-poupar-rendimento.png)

> As regras detalhadas de juros vêm do servidor e, por enquanto, aparecem em inglês. Resumo das regras aprovadas: taxa base de 3% ao ano sobre até TST 50.000,00. Os bônus podem levar a taxa total a até 4,5% ao ano. Há um desafio de poupança e um programa de indicação.

### Marcos

**Ver sequências e conquistas** mostra sua sequência de dias poupando, o mapa de atividade e os selos conquistados.

![Marcos e selos](imagens/13b-poupar-conquistas.png)

---

## 6. Gastos e análises

![Gastos e análises](imagens/14-gastar.png)

As abas do topo organizam a seção:

- **Análises:** gastos do mês, **Disponível para gastar** (saldo menos automações e contas a vencer), entradas e saídas, gastos por categoria, principais estabelecimentos e a tendência de seis meses. Use **Categoria** para filtrar.
- **Orçamentos:** defina um limite mensal por categoria. Escolha a **Categoria**, informe o **Limite mensal (TST)** e clique em **Salvar alterações**. O cartão do orçamento mostra quanto já foi gasto.

  ![Orçamentos](imagens/15-gastar-orcamentos.png)

- **Atividade:** lista de transações com busca e filtro por categoria. Em **Detalhes →** você pode mudar a categoria ou adicionar uma observação.

  ![Atividade](imagens/16-gastar-atividade.png)

- **Contas:** lembretes de contas a vencer.

---

## 7. Investimentos

A corretora é **simulada**: ativos, preços e ordens são sintéticos.

### Abrir a corretora

1. Em **Investimentos**, marque **Aceito os termos da corretora sintética…**.
2. Clique em **Abrir corretora simulada**.
3. Informe o **Valor da transferência (TST)** a partir da sua conta e clique em **Continuar transferência**. Esse valor vira o seu **poder de compra**.

![Abrir a corretora simulada](imagens/17-investir-abrir-corretora.png)

### Acompanhar a carteira

A página da carteira mostra:
- o valor total e o retorno não realizado;
- a alocação por classe de ativo e setor;
- seus ativos (cotas, custo médio, preço atual e retorno);
- a área para movimentar o saldo entre o banco e a corretora;
- rendimentos e dividendos.

![Carteira de investimentos](imagens/18-investir.png)

Clique em um ativo para ver o preço, o histórico e os dados declarados.

![Página de um ativo](imagens/18a-investir-ativo.png)

### Comprar ou vender

1. Abra o ativo e clique em **Comprar <código> →** (por exemplo, **Comprar AAPL →**) ou, se já tiver o ativo, em **Vender posição →**.
2. Confira a operação (**Compra** ou **Venda**) e escolha o tipo de ordem (**Mercado** ou limitada) e a validade.
3. Informe o **Valor da operação (TST)** e clique em **Revisar ordem**.
4. Autorize a ordem como descrito na [seção 8](#8-revisar-e-autorizar-uma-instrução).

![Montar uma ordem](imagens/19-investir-ordem.png)

### Investimento automático

Em **Investimentos automáticos →** você cria instruções recorrentes de investimento ou de poupança em cofre. Escolha o ativo, o valor (mínimo TST 5,00), a frequência (**Diário**, **Semanal**, **Quinzenal** ou **Mensal**) e a data da primeira execução, e clique em **Revisar instrução recorrente**. Ali também fica a sua **preferência de risco**, que nunca negocia nem rebalanceia nada sozinha.

![Investimento automático](imagens/18b-investir-automatizar.png)

### Acompanhamento e favoritos

A aba **Acompanhamento e rendimentos** reúne posições, a lista de favoritos e o histórico de rendimentos.

![Acompanhamento e rendimentos](imagens/18c-investir-favoritos.png)

> Os avisos regulatórios da corretora vêm do servidor e, por enquanto, aparecem em inglês. Eles lembram que tudo é simulado, que TST não tem valor e que não há cobertura de seguro nem conexão com bolsa.

---

## 8. Revisar e autorizar uma instrução

Operações sensíveis exigem que você **confirme sua identidade** de novo, vinculada aos termos exatos daquela operação. Isso vale, por exemplo, para ordens de investimento, revelar os dados de um cartão e algumas transferências.

1. **Revisar.** A tela **Revisar e autorizar** lista os termos exatos: valor, preço, quantidade, operação, tipo de ordem e validade. Também mostra a referência, o resumo criptográfico e o horário em que a aprovação expira (3 minutos).

   ![Revisar e autorizar](imagens/20-autorizar-a-revisar.png)

2. **Confirmar identidade.** Clique em **Confirmar identidade para autorizar →** e informe sua senha na página do emissor.

   ![Confirmar identidade](imagens/20-autorizar-b-confirmar-identidade.png)

3. **Enviar.** De volta ao portal, clique em **Enviar instrução aprovada**.

   ![Enviar a instrução aprovada](imagens/20-autorizar-c-enviar.png)

4. **Comprovante.** O **Comprovante da instrução** mostra o resultado real (por exemplo, **Executada**) com os valores lançados.

   ![Comprovante da instrução](imagens/20-autorizar-d-comprovante.png)

Se a aprovação expirar, clique em **Atualizar autorização** e confirme a identidade de novo. A autorização vale apenas para aqueles termos exatos. Uma ordem limitada enviada ainda não é uma operação executada.

---

## 9. Cartões e carteira

![Cartões e carteira](imagens/21-carteira.png)

- **Criar um cartão virtual:** escolha a conta, dê um nome ao cartão e clique em **Criar cartão sintético**. O cartão pode ser **congelado** e **descongelado** a qualquer momento.
- **Experimente uma compra sintética:** escolha o estabelecimento, a categoria e o valor, e clique em **Revisar compra sintética**. Útil para testar orçamentos e arredondamentos.
- **Bancos conectados:** vincule um banco simulado (instituição, nome da conta e últimos quatro dígitos) com **Conectar conta sintética**. Depois informe um valor em **Adicionar dinheiro de teste (TST)** e clique em **Revisar depósito de teste** para trazer TST para a sua conta.

---

## 10. Contas

![Contas](imagens/22-contas.png)

Para cada conta você vê:
- o **saldo disponível**, o valor **lançado** e o valor **bloqueado**, cada um separado;
- os cuidados com a conta: **Congelar saídas**, **Solicitar encerramento da conta** e **Pedir suporte**;
- as prévias de regras periódicas e as ofertas financeiras do produto;
- o **Histórico de transações**, com filtro de datas (**De** / **Até (exclusive)**).

O saldo disponível já desconta os bloqueios ativos.

---

## 11. Pagamentos

![Pagamentos](imagens/23-pagamentos.png)

- **Receber:** em **Compartilhe para receber**, escolha a conta e clique em **Mostrar referência de recebimento**. Envie essa referência a outro titular sintético (por exemplo, de `alice` para `bob`).
- **Destinatários:** adicione um destinatário pela referência de recebimento, por um código de pagamento (texto de um QR lido) ou, na rede externa simulada, por número de roteamento e conta.
- **Fazer um pagamento:** escolha o destinatário e o valor. Antes de aprovar, revise a tarifa exata e o total.
- **Transferências para o dia seguinte:** pagamentos em lote pela rede simulada.
- **Pessoas favoritas:** salve referências usadas com frequência.
- **Pedir ou dividir uma despesa:** envie um pedido de pagamento com a parte de cada pessoa. Um pedido não é uma transferência: quem recebe ainda precisa pagar.
- **Entradas e devoluções** e **Seus pagamentos** mostram o andamento de cada pagamento.

---

## 12. Extratos e documentos

![Extratos e documentos](imagens/24-documentos.png)

- Os **extratos mensais** de cada conta ficam disponíveis após o fechamento do mês (UTC).
- Em **Seus pedidos de dados** você pode pedir uma cópia dos extratos, a correção de um extrato, a exclusão de extratos, a exportação dos seus dados pessoais ou parar o uso dos dados para marketing e análises.
- **Como guardamos documentos** explica a política sintética de retenção: os extratos ficam guardados por sete anos após o fim do mês.

---

## 13. Solicitações

![Suas solicitações](imagens/25-solicitacoes.png)

Lista as solicitações de abertura de conta com o estado de cada uma (**Em andamento**, **Conta pronta**). Clique em **Continuar solicitação** para retomar uma solicitação salva ou em **Abrir uma conta** para começar outra.

---

## 14. Perfil e segurança

![Perfil e segurança](imagens/27-perfil.png)

- **Verifique seu e-mail** e solicite a troca do e-mail com verificação.
- **Abrir configurações de segurança** leva às configurações do emissor de identidade (senha e sessões).
- **Sair de todos os lugares** desconecta todos os dispositivos. Use essa opção se perder o celular ou se usou um dispositivo compartilhado.
- **Acesso a caixas eletrônicos** vincula uma conta ao canal de caixa eletrônico simulado.

---

## 15. Aplicativos conectados e compartilhamento

![Aplicativos conectados e compartilhamento](imagens/28-compartilhamento.png)

- **Aplicativos conectados:** apps parceiros que você autorizou. Você pode revogar qualquer um a qualquer momento.
- **Compartilhar uma conta:**
  1. A outra pessoa clica em **Mostrar minha referência** e envia a referência a você. Ela vale por 24 horas.
  2. Escolha a conta, cole a **Referência da pessoa** e escolha o que ela pode fazer: **Ver saldos e atividade** ou **Ver e fazer pagamentos até um limite**.
  3. Escolha o prazo (7, 30 ou 90 dias) e clique em **Compartilhar acesso**.
- A interrupção de um compartilhamento vale na hora.

---

## 16. Preferências e API

![Preferências e API](imagens/29-preferencias.png)

- **Aparência:** claro, escuro ou conforme o dispositivo.
- **Ocultar patrimônio na visão geral**, **Notificações de atividade financeira** e **Novidades de produtos**. Clique em **Salvar alterações**.
- **Personalize seus objetivos:** reserva de emergência, viagens, casa própria, investir e orçamento do dia a dia. A personalização nunca movimenta dinheiro.
- **Relatório de atividades personalizado:** escolha a conta e o período (até 366 dias) e clique em **Gerar relatório de atividades**.
- **Acesso à API para desenvolvedores:** crie um token de leitura com escopo (`accounts:read`, `transactions:read`, `portfolio:read`). O token aparece uma única vez.

---

## 17. Notificações

![Notificações](imagens/30-notificacoes.png)

Filtre por categoria (**Transações**, **Poupança**, **Investimentos**, **Segurança**) ou mostre **Somente não lidas**. Use **Abrir →** para ir ao item, **Marcar como lida** para cada aviso ou **Marcar todas como lidas**. Em **Preferências de mensagens** você escolhe quais tipos de mensagem quer receber.

> Os títulos e textos das notificações vêm do servidor e, por enquanto, aparecem em inglês.

---

## 18. Ajuda e suporte

![Ajuda e suporte](imagens/31-ajuda.png)

Acompanhe seus pedidos de suporte e envie informações adicionais quando a equipe pedir. Os pedidos abertos em outras telas (por exemplo, **Pedir suporte** em **Contas**) aparecem aqui.

---

## 19. Usar no celular

O portal se adapta a telas pequenas. A barra inferior dá acesso rápido a **Início**, **Poupar**, **Gastar**, **Investir** e **Perfil**.

| Início | Poupar |
| --- | --- |
| ![Início no celular](imagens/32-celular-inicio.png) | ![Poupar no celular](imagens/33-celular-poupar.png) |

Também existe um aplicativo nativo para Android. Veja o [README](../../README.pt-BR.md).

---

## 20. Central de operações (equipe)

A central de operações é usada pela equipe do banco. Ela segue o princípio **executor e aprovador** (*maker-checker*): quem propõe uma mudança não pode aprová-la. Toda ação é conferida pelo servidor com a autoridade atual da pessoa. O menu lateral mostra apenas as áreas que o seu papel permite.

### Entrar

1. Abra `http://127.0.0.1:4301` e clique em **Entrar em operações**.

   ![Página inicial da central de operações](imagens/40-operacoes-boas-vindas.png)

2. Entre com `reviewer`, `approver` ou `security`.

A primeira tela é a primeira área do menu que o seu papel permite usar: **Filas de revisão** para `reviewer` e `approver`, **Registro de acessos** para `security`. O menu mostra só as áreas do seu papel.

| `reviewer` (executor) | `approver` (aprovador) | `security` (acessos) |
| --- | --- | --- |
| ![Menu do executor](imagens/41-operacoes-inicio-reviewer.png) | ![Menu do aprovador](imagens/62-operacoes-inicio-approver.png) | ![Menu de segurança](imagens/65-operacoes-inicio-security.png) |

### Áreas

| Área | Para que serve |
| --- | --- |
| **Filas de revisão** | Casos abertos nas suas filas, com origem, evidências e histórico de disposições. |
| **Produtos e preços** | Propor versões de produto, preços e termos, publicadas após revisão independente. |
| **Registro de acessos** | Propor, aprovar e revogar concessões de papéis com escopo e validade. |
| **Segurança** | Recuperação de conta, recertificação de acessos e achados de segurança, com decisão de outra pessoa. |
| **Controles do trilho** | Pausar ou retomar novos envios na rede de pagamentos simulada e ver a política vigente e seus limites. |
| **Finanças periódicas** | Ofertas financeiras, ativações de conta e execuções por período. |
| **Finanças e razão** | Totais de controle, evidências de liquidez, mapeamentos contábeis e recibos de lançamento. |
| **Entrega de auditoria** | Eventos de auditoria pendentes, confirmações e novas tentativas. |
| **Correções financeiras** | Solicitar e aprovar estornos integrais com linhagem exata do diário. |
| **Políticas periódicas** | Políticas versionadas, calendários úteis e prévias de cálculo. |
| **Consulta de pagamento** | Inspecionar instruções de pagamento, a referência de lançamento e a conciliação. |
| **Registros e retenção** | Extratos imutáveis, pedidos de titulares de dados e descarte com evidências. |
| **Monitor de operações** | Instantâneo operacional, alertas de plantão (reconhecer e escalar) e mensagens seguras ao cliente. |
| **Atendimento assistido** | Atuar por um cliente verificado, por canal (agência, central de atendimento ou private banker), com finalidade e prazo. |
| **Canal de caixa eletrônico** | Limites e operações permitidas no caixa eletrônico simulado e autorizações recentes. |
| **Trilho em lote** | Janelas de corte, arquivos e lançamentos da rede em lote, com o botão **Fechar janela agora**. |
| **Roteamento de pagamentos** | Saúde dos provedores simulados e políticas de roteamento (em modo sombra). |
| **Previsão de liquidez** | Restrições, ações automatizadas e versões da política de margem mínima. |
| **KPIs de resultado** | Calcular instantâneos de indicadores a partir dos registros sintéticos locais. |
| **Armazém governado** | Conjuntos de dados, versões de esquema, quarentena, carga retroativa e instantâneos. |
| **Públicos e jornadas** | Montar públicos (contato de serviço ou marketing, respeitando o consentimento) e ver mensagens de parceiros. |
| **Parceiros e consentimento** | Propor clientes parceiros com escopos e cotas, com decisão de outra pessoa. |

Exemplos de telas:

![Filas de revisão](imagens/42-operacoes-cases.png)

![Produtos e preços](imagens/43-operacoes-configuration.png)

![Controles do trilho](imagens/44-operacoes-rails.png)

![Finanças periódicas](imagens/45-operacoes-finance-periodic.png)

![Finanças e razão](imagens/46-operacoes-finance.png)

![Entrega de auditoria](imagens/47-operacoes-finance-audit.png)

![Correções financeiras](imagens/48-operacoes-finance-corrections.png)

![Políticas periódicas](imagens/49-operacoes-finance-policies.png)

![Consulta de pagamento](imagens/50-operacoes-payments.png)

![Registros e retenção](imagens/51-operacoes-records.png)

![Monitor de operações](imagens/52-operacoes-operations.png)

![Atendimento assistido](imagens/53-operacoes-assisted.png)

![Canal de caixa eletrônico](imagens/54-operacoes-atm.png)

![Trilho em lote](imagens/55-operacoes-batch.png)

![Roteamento de pagamentos](imagens/56-operacoes-routing.png)

![Previsão de liquidez](imagens/57-operacoes-liquidity.png)

![KPIs de resultado](imagens/58-operacoes-outcomes.png)

![Armazém governado](imagens/59-operacoes-analytics.png)

![Públicos e jornadas](imagens/60-operacoes-audiences.png)

![Parceiros e consentimento](imagens/61-operacoes-partners.png)

![Registro de acessos](imagens/63-operacoes-roles.png)

![Segurança](imagens/64-operacoes-security.png)

### Fluxo típico de aprovação

1. `reviewer` propõe uma mudança, por exemplo uma nova versão de produto em **Produtos e preços**.
2. `approver` entra, revisa a proposta com as evidências e aprova ou recusa.
3. A mudança só vale depois da aprovação, e o histórico guarda quem propôs e quem decidiu.

---

## 21. Dúvidas frequentes

**O dinheiro é real?**
Não. TST é uma moeda de teste sem valor monetário, e todo o ambiente é sintético.

**Digitei um valor e recebi um erro.**
Use no máximo duas casas decimais e não use separador de milhar: `1500,00` funciona, `1.500,00` não.

**Por que alguns textos aparecem em inglês?**
A interface está traduzida, mas alguns textos vêm prontos do servidor: termos de produto, regras de juros, avisos da corretora, títulos de notificações e descrições de públicos. Eles ainda não têm versão em português.

**A aprovação expirou antes de eu confirmar.**
Clique em **Atualizar autorização** e confirme sua identidade de novo. Cada aprovação dura 3 minutos.

**Como volto ao português depois de testar outro idioma?**
Use o seletor de idioma no topo da página e escolha **Português (Brasil)**.

**Onde está o roteiro de testes?**
Veja o [roteiro local de ponta a ponta da experiência do cliente](../implementation/ui/LOCAL_CX_TEST.pt-BR.md).
