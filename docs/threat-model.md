# Modelo de ameaças

## Ativos
Código e histórico Git, credenciais e segredos, dados de projetos, tokens do Discord, integridade dos ambientes e trilhas de auditoria.

## Limites de confiança e ameaças
- Discord: usuários não autorizados, servidores/canais não listados, botões e eventos forjados ou repetidos.
- Conteúdo: prompt injection em mensagens, anexos, arquivos, código, documentação, respostas de ferramentas e saída de modelos.
- Ferramentas e filesystem: abuso de permissões, path traversal, symlinks e execução fora da área permitida.
- Operação: vazamento acidental em logs/respostas, abuso de taxa, credencial comprometida e ausência de aprovação humana.

## Controles implementados
O backend usa allowlists explícitas de IDs de usuário, guild e canal, grants de permissão por ferramenta, negação padrão e rate limiting por usuário. Cargo/role do Discord não participa da autorização. O adaptador verifica a política antes de chamar AgentService. Há primitives de aprovação de uso único, auditoria sem conteúdo, wrapper `Secret`, redator e resolvedor de caminhos conservador.

`UntrustedContent` marca dados externos como não confiáveis; mantenha instruções do sistema e políticas em canal separado. Nunca promova texto marcado a instrução confiável. O modelo não decide autorização: verifique novamente no backend imediatamente antes de cada leitura privada ou efeito colateral.

## Limitações e operação segura
As allowlists e grants ainda precisam ser alimentadas por configuração segura no composition root. O armazenamento de segredos em memória não substitui um vault/KMS. O rate limiter é local ao processo e não distribuído. Aprovação precisa ser associada ao ator, ação e parâmetros antes de uso em produção. Auditoria atual usa tracing e precisa de sink persistente protegido contra alteração para produção. `safe_path` reduz traversal/symlink, mas operações sensíveis devem usar handles relativos seguros para evitar corridas TOCTOU. Não há executor/sandbox implementado. Botões e interações Discord ainda não estão registrados; toda nova rota precisa chamar os mesmos controles no servidor.

## Risco residual prioritário
Uma integração futura pode ignorar essas primitives. Repositórios e segredos não devem ser expostos até wiring, revalidação de autorização em cada operação, armazenamento de auditoria durável, aprovação contextual e sandbox isolado serem implementados e verificados.
