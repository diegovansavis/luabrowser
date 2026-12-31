# Lua Browser

Navegador leve e rápido para Windows, baseado em **Chromium** (motor WebView2 da Microsoft — já vem no Windows 10/11). Feito em **Rust**: executável pequeno, sem instalar navegador inteiro, memória baixa. O jeito de usar é inspirado nos navegadores modernos (abas no topo, escudo de privacidade, janela anônima), com identidade e código 100% próprios — nada de marca, nome ou código de terceiros.

## Recursos

- **Abas** múltiplas no topo, com avatar do site, indicador de carregando, aba anônima marcada e fechamento no X; fechar a última aba abre uma nova
- **Janela única** com instância única (abrir de novo traz a janela para frente), sem console, maximizar/restaurar/minimizar, lembra tamanho e posição
- **Barra de navegação**: voltar, avançar (inclusive botões do mouse), recarregar, página inicial, barra de endereço grande com **cadeado/aviso de segurança**, sugestões ao digitar (favoritos + histórico + busca), endereço abre site e texto pesquisa no mecanismo escolhido
- **Escudo de anúncios e rastreadores** ligado por padrão: bloqueia no pedido de rede antes de baixar (EasyList, EasyPrivacy e uAssets, listas abertas atualizadas automaticamente a cada 7 dias) e esconde o espaço vazio que sobra. O escudo mostra quantos itens foram bloqueados na página e desliga/religa o bloqueio só naquele site com um clique
- **Busca na página** com Ctrl+F: contador de resultados, anterior/próximo e fechar
- **Favoritos** de verdade: estrela na barra, lista no menu, faixa de favoritos que mostra/esconde, tudo salvo entre sessões
- **Histórico** com título, endereço e data, busca, abrir de novo, apagar item e limpar tudo com confirmação
- **Downloads** de verdade em `Downloads\Lua Browser` (pasta configurável): nome, progresso e tamanho, pausar/continuar/cancelar, abrir arquivo e abrir pasta, limpar lista — sem travar a navegação
- **Janela anônima** separada (InPrivate): visual marcado, sem misturar cookies/sessão, sem guardar histórico, favoritos novos nem downloads na lista
- **Tema** claro, escuro ou seguir o Windows; **zoom** por Ctrl+±/0 e zoom padrão configurável
- **Configurações** completas: página inicial, mecanismo de pesquisa, abrir com abas da última vez ou página inicial, pasta de downloads, barra de favoritos, tema, zoom, bloqueio ligado/desligado e limpar dados de navegação com confirmação
- **Página de erro** própria com "Tentar de novo" e "Voltar" — nunca tela branca
- **Sessão restaurada** ao reabrir
- **Privacidade**: tracking prevention, não rastrear, limpar cookies/cache/dados; nada de guardar senha, cartão ou dado pessoal
- **Menu principal** completo e escuro legível: nova aba/janela/anônima, histórico, downloads, favoritos, extensões, barra de favoritos, buscar na página, imprimir, zoom, configurações, limpar cookies/cache, ajuda e sair
- **Extensões Chromium descompactadas**: gerenciador com instalar de pasta (manifest.json), permissões mostradas antes, ativar/desativar e remover. Limite real do motor WebView2: a Chrome Web Store não instala direto e popup/badge da extensão não aparece
- **Navegador padrão**: registrado como candidato http/https; em Configurações, botão abre a tela oficial do Windows para confirmar (nada forçado)
- **Atualização automática** via releases do GitHub: janela escura arredondada com notas numeradas, progresso com porcentagem e botão grande em pílula (sem "Depois")
- **Log de erros** discreto em `%LOCALAPPDATA%\VelozBrowser\log.txt` (só erros, sem endereços nem dados pessoais)

### Sobre o bloqueio de anúncios (honestidade)

O Lua Browser bloqueia anúncios e rastreadores com listas abertas mantidas pela comunidade, atualizadas sozinhas — inclusive a maior parte dos anúncios do YouTube antes, durante e ao lado do vídeo, sem quebrar o player. **Nenhum bloqueador garante 100% para sempre**, porque o YouTube muda a forma de exibir anúncios com frequência; por isso as listas andam sozinhas e a regra pode ser ajustada sem versão nova do programa. Se um anúncio escapar ou um site quebrar, o escudo desliga o bloqueio só naquele site em um clique e lembra a escolha.

## Instalador e Atualização

- **Instalador pequeno** (Inno Setup, por usuário, sem pedir administrador): compilado uma vez só, baixa a versão mais nova direto do GitHub na hora de instalar (com conferência de tamanho e SHA-256) e instala por usuário (a pasta interna antiga é mantida para a atualização não perder dados), com atalho em Programas e (opcional) área de trabalho. A primeira abertura depois de instalar abre direto no Google (página inicial padrão), mesmo com sessão antiga deixada na pasta de dados, sem apagar favoritos, histórico nem configurações; a página inicial escolhida nas configurações continua valendo nas aberturas seguintes.
- **Atualização automática delta**: ao abrir e enquanto o navegador está aberto, puxa do GitHub somente os arquivos novos ou alterados, instala em silêncio e reabre sozinho na versão nova preservando abas, favoritos, histórico e configurações.

## Requisitos

Windows 10 1809+ / Windows 11 com **WebView2 Runtime** (já instalado na maioria dos PCs; o instalador do Edge/Office também fornece).

## Desenvolvimento

```powershell
cargo build --release
```

Requer `C:\msys64\ucrt64\bin` no PATH (dlltool/windres do MSYS2 para o target GNU).

## Segurança

Não injeta nada em processos, não coleta dados: favoritos, histórico, configurações e downloads ficam apenas em JSON local na pasta de dados do usuário. SmartScreen do Chromium fica desativado para não bloquear navegação comum; o restante das proteções do WebView2 permanece.
