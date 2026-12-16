# Política de Segurança

## Reportando uma vulnerabilidade

Se você encontrou uma vulnerabilidade de segurança real no Slot2Sync (não
um bug comum — use as Issues normais para isso), **não abra uma issue
pública** detalhando como explorá-la.

Em vez disso, use o [GitHub Security Advisories](https://github.com/jIDvDIj/slot2sync/security/advisories/new)
deste repositório para reportar de forma privada. Isso notifica diretamente
o mantenedor sem expor detalhes de exploração publicamente antes de existir
uma correção.

Inclua, se possível:

- Passos para reproduzir.
- Impacto (o que um atacante consegue fazer).
- Versão/commit afetado.

## O que está fora de escopo

- Relatórios sobre as credenciais OAuth embutidas no binário estarem
  "expostas". Todos os clients do Slot2Sync são públicos (apps instalados):
  a RFC 8252 e a documentação do Google partem do princípio de que um app
  distribuído a dispositivos não guarda segredo, e o que protege a troca do
  authorization code é o PKCE mais a validação de `state`. O
  `client_secret` do client desktop do Google acompanha o binário porque o
  token endpoint do Google o exige, e não é tratado como confidencial. Os
  clients mobile e os de Dropbox e OneDrive não têm secret algum.
- Relatórios de dependências com CVE já cobertos pelo `cargo-audit`/
  `cargo-deny` do CI ou pelo Dependabot — esses já são monitorados
  automaticamente.

## Escopo

Este projeto sincroniza arquivos locais (saves/savestates de emuladores)
com o Google Drive via uma conta que o próprio usuário conecta. O modelo de
ameaça relevante é: proteção do refresh token no keyring/SQLite local e
integridade do fluxo OAuth (PKCE, validação de `state`, e o casamento do
redirect recebido com o esperado).
