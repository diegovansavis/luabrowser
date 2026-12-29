VelozBrowser 1.2.0 — nova interface + correção de anúncios do YouTube

Interface redesenhada por completo, com identidade própria:
- Abas em pílulas arredondadas com avatar do site, título legível,
  indicador de carregamento, fechamento em um clique e rolagem horizontal
  quando há muitas abas — nenhuma aba some nem espreme o texto
- Barra de endereço em cápsula com cadeado/aviso, escudo com contador de
  bloqueios e estrela de favorito dentro da barra
- Botões da barra todos no mesmo tamanho e estilo, com ícones vetoriais
  próprios e resposta visual ao passar o mouse
- Sugestões ao digitar em cartão arredondado com navegação por teclado
- Barra de favoritos em pílulas, menu principal e menu de botão direito em
  cartão moderno com ícones e atalhos
- Página de nova guia própria com busca em destaque e favoritos
- Janela anônima com identidade visual roxa própria
- Histórico, downloads e configurações no mesmo visual das janelas novas
- Página de erro própria, painel do escudo em cartão claro e fácil de ler
- Temas claro, escuro e "seguir o Windows" aplicados em tudo, sem quebrar
  cor, ícone, menu ou janela de configuração

YouTube — anúncio patrocinado corrigido na raiz:
- O anúncio chegava pela resposta da API interna do YouTube, não por URL
  bloqueável. Agora há três camadas: regras de rede próprias para os
  endpoints de anúncio, limpeza visual (CSS) dos espaços de anúncio e um
  script que limpa os campos de anúncio das respostas da API — sem tela
  preta, sem travar o vídeo e sem afetar login, comentários e botões
- Regras "|||dominio" das listas que nunca casavam foram corrigidas

Preservado: janela única sem console, instância única, abas e sessão
restaurada, navegação, sugestões, atalhos, favoritos, histórico, downloads,
janela anônima, configurações, página de erro, menu de contexto, busca na
página (Ctrl+F), zoom, atualização silenciosa sem botão e instalador rápido.

Honestidade: nenhum bloqueador de anúncios garante 100% para sempre — o
YouTube muda a forma de exibir anúncios com frequência. As listas são
atualizadas sozinhas e o bloqueio por site pode ser desligado no escudo.
