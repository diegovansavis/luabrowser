# VelozBrowser

Navegador leve e rápido para Windows, baseado em **Chromium** (motor WebView2 da Microsoft — já vem no Windows 10/11). Feito em **Rust**: executável de ~2,6 MB, sem instalar navegador inteiro, memória baixa.

## Recursos

- **Abas** múltiplas, incluindo **aba anônima** (InPrivate, sem histórico)
- **Barra de endereço** com autocomplete de esquema (`site.com` → `https://site.com`)
- **Voltar / avançar / recarregar / página inicial**
- **Favoritos** (estrela ★ na barra; faixa de favoritos embaixo do topo)
- **Histórico** local (últimas 2.000 páginas) com busca por duplo clique
- **Downloads** silenciosos em `Downloads\VelozBrowser`, sem diálogo
- **Configurações**: página inicial, restaurar abas, não rastrear (tracking prevention), bloquear pop-ups
- **Privacidade**: tracking prevention do Chromium ligado, opção de limpar cookies/cache/dados
- **Sessão restaurada** ao reabrir
- **Visual moderno** executivo: barra de abas e ferramentas própria, ícone próprio
- **Atualização automática** silenciosa via releases do GitHub (sem "Depois")
- **Log de erros** discreto em `%LOCALAPPDATA%\VelozBrowser\log.txt` (só erros reais, teto 512 KB)

## Instalador

Inno Setup, por usuário (não pede administrador): instala em `%LOCALAPPDATA%\Programs\VelozBrowser`, com atalho em Programas e (opcional) área de trabalho.

## Requisitos

Windows 10 1809+ / Windows 11 com **WebView2 Runtime** (já instalado na maioria dos PCs; o instalador do Edge/Office também fornece).

## Desenvolvimento

```powershell
cargo build --release
```

Requer `C:\msys64\ucrt64\bin` no PATH (dlltool/windres do MSYS2 para o target GNU).

## Segurança

Não injeta nada em processos, não coleta dados: favoritos, histórico e downloads ficam apenas em JSON local na pasta de dados do usuário. SmartScreen do Chromium fica desativado para não bloquear navegação comum; o restante das proteções do WebView2 permanece.
