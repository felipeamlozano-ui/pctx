## Resumo
Descreva objetivamente o que mudou e por quê.

## Tipo de mudança
- [ ] `feat` (nova funcionalidade / novo guard)
- [ ] `fix` (correção de bug)
- [ ] `perf` (redução de latência ou tokens)
- [ ] `docs` (documentação / README / templates)
- [ ] `test` (testes / benchmarks)
- [ ] `refactor` (refatoração sem mudar comportamento)

## Impacto em tokens & latência (quando aplicável)
| Métrica | Antes | Depois | Delta |
| :--- | :---: | :---: | :---: |
| Bytes / tokens | | | |
| Latência `p50` (ms) | | | |

## Checklist de verificação
- [ ] `cargo test --test brain_suite` passando
- [ ] `cargo test --bin pctx` passando
- [ ] `cargo build --release` sem erros (se alterou binário/hooks/setup)
- [ ] Sem segredos, tokens, `.env`, `.db` ou transcripts privados no diff
- [ ] `README.md` atualizado se houve mudança de CLI, flag ou comportamento
