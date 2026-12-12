# Contribuindo com o Slot2Sync

Obrigado pelo interesse em contribuir. Antes de abrir um PR, leia isto.

## Fluxo de contribuição

1. Faça um fork do repositório e trabalhe numa branch própria.
2. Abra um Pull Request contra a `main`. Todo PR passa por CI (lint, format,
   testes Rust em Windows/Linux, clippy, cargo-audit, cargo-deny, cobertura)
   e exige aprovação do mantenedor antes de ser mesclado — inclusive PRs de
   colaboradores frequentes.
3. Siga [Conventional Commits](https://www.conventionalcommits.org/) nas
   mensagens (`tipo(escopo): descrição`), em inglês. O escopo é o componente
   afetado (`sync`, `auth`, `storage`, `drive`...); omita se a mudança não for
   específica de um componente (build, docs). Se a mudança resolve uma issue
   existente, referencie-a no corpo do PR (ex. `Closes #42`).
4. Rode `sh scripts/install-hooks.sh` uma vez após clonar, para instalar os
   hooks de validação de commit.

## Autoria

O `AUTHORS` é gerado a partir do git log (`sh scripts/update-authors.sh`),
usando o nome e e-mail do seu `git config` — identidades duplicadas são
unificadas via `.mailmap`. Não edite o arquivo manualmente.

## Credenciais do Google OAuth — use as suas, não peça as de produção

O Slot2Sync se autentica no Google Drive via OAuth2 + PKCE. Para rodar e
testar o fluxo de login **localmente**, você precisa do seu **próprio**
OAuth Client ID do Google Cloud Console — nunca peça ou compartilhe o
`client_id`/`client_secret` de produção do projeto.

Passos:

1. Crie um projeto no [Google Cloud Console](https://console.cloud.google.com/).
2. Configure a tela de consentimento OAuth (tipo "Externo" está OK para
   testes — o escopo usado, `drive.file`, é não-sensível e não exige
   verificação do Google).
3. Crie uma credencial OAuth do tipo **Aplicativo para computador** (Desktop
   app) — é o mesmo tipo usado em produção no desktop. Não há URI de
   redirecionamento a cadastrar: o loopback em `127.0.0.1` é implícito nesse
   tipo de client, o que permite a porta efêmera que o app abre a cada login.
   Para testar o fluxo mobile, crie também um client do tipo **Android** com o
   pacote `com.slot2sync.app` e o SHA-1 do seu keystore de debug.
4. Copie `.env.example` para `.env` na raiz do repositório e preencha
   `SLOT2SYNC_GOOGLE_CLIENT_ID` e `SLOT2SYNC_GOOGLE_CLIENT_SECRET` com os
   valores do seu client de teste (e `SLOT2SYNC_GOOGLE_MOBILE_CLIENT_ID`, se
   for mexer no mobile). O secret do client desktop não é confidencial: ele
   acompanha o binário porque o token endpoint do Google o exige mesmo com
   PKCE.
5. **Nunca** faça commit do seu `.env` — ele já está no `.gitignore`.

Se seu PR não envolve o fluxo de autenticação, você pode rodar o app sem
essas variáveis: ele inicia normalmente, só a conexão ao Drive fica
indisponível.

## Build Android — tenha um JDK 17 instalado

Só isso. Não configure `JAVA_HOME`: o repositório declara a JVM exigida em
`src-tauri/gen/android/gradle/gradle-daemon-jvm.properties`, e o Gradle acha
sozinho um JDK 17 instalado na máquina.

```powershell
winget install EclipseAdoptium.Temurin.17.JDK
```

A versão 17 é o mínimo e o padrão declarados pelo Android Gradle Plugin, e é a
mesma que o job de release usa (`actions/setup-java` em
`.github/workflows/release.yml`), então o build local exercita a combinação que
vai gerar o APK publicado.

Por que o arquivo de critérios existe: o guia de pré-requisitos do Tauri manda
apontar `JAVA_HOME` para o JBR que vem com o Android Studio, e nas versões
atuais esse JBR é o Java 25, enquanto o wrapper deste projeto é o Gradle 8.14.3,
que roda até o Java 24. Sem o arquivo, o build falha ao avaliar o
`settings.gradle` com uma mensagem que não diz qual é o problema:

```
BUG! exception in phase 'semantic analysis' in source unit '_BuildScript_'
Unsupported class file major version 69
```

Toolchains do Java não resolveriam esse caso, porque configuram a compilação e
não o processo que roda o Gradle. O que seleciona a JVM do daemon é o
`JAVA_HOME` ou, com precedência sobre ele, esse arquivo de critérios.

## O que NÃO fazer em um PR

- Não altere `.github/workflows/*.yml`, `src-tauri/build.rs`,
  `package.json` ou `Cargo.toml` "de passagem" dentro de um PR sobre outra
  coisa — essas áreas exigem revisão extra por afetarem o pipeline de
  build/release e o manuseio de credenciais.
- Não commite arquivos gerados localmente (`src-tauri/gen/android/`
  contém partes versionadas e partes ignoradas de propósito — veja o
  `.gitignore` antes de forçar a inclusão de algo).
- Não inclua segredos, tokens ou credenciais reais em código, testes ou
  mensagens de commit, mesmo de exemplo.
