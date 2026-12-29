VelozBrowser 1.3.0 — correções da janela + ícone dos sites nas abas

Correções de erros graves relatados no uso real:
- Janela abria pequena e colada no canto, escondendo a barra de título e
  os botões de minimizar, maximizar e fechar. Causa raiz: a posição da
  janela era salva em coordenadas erradas. Agora o tamanho, a posição e o
  estado maximizado são lembrados corretamente — inclusive ao fechar sem
  ter movido a janela — e uma posição inválida ou fora da tela abre a
  janela num tamanho confortável e centralizado
- Alt+F4 não fechava o navegador em algumas situações. Corrigido: as
  teclas do sistema voltam a chegar ao Windows e o Alt+F4 fecha de
  verdade com o foco na página, na barra de endereço ou em qualquer painel
- A interface não acompanhava o tema claro/escuro do Windows. Agora o
  VelozBrowser lê a configuração real do sistema e repinta sozinho na
  hora quando o Diego troca o tema do Windows, sem fechar o navegador

Ícone dos sites nas abas:
- Cada aba mostra o ícone de verdade do site (Google, YouTube e qualquer
  outro), buscado automaticamente pelo próprio navegador e atualizado
  quando a aba navega, recarrega ou restaura a sessão
- Enquanto o ícone carrega aparece o indicador de carregamento; se o site
  não tiver ícone, cai no avatar com a inicial no mesmo padrão visual
- O mesmo ícone aparece na barra de favoritos e na página de nova guia

Preservado: interface nova completa, bloqueio de anúncios com a correção
do YouTube, temas claro/escuro/sistema, atualização silenciosa sem botão,
instalador rápido igual ao do LimpaApp, sessão e dados do usuário.
