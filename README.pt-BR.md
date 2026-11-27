[English](README.md) | [Português (BR)](README.pt-BR.md)

# Discord Proxy

Um launcher leve (~600 KB) e independente para Windows, escrito em Rust puro (apenas `std`, sem dependências externas), criado para liberar o compartilhamento de tela (Screen Share) no Discord em regiões bloqueadas sem precisar manter uma VPN ou proxy ativo o tempo todo.

## Como Funciona

1. Escolha o tipo de proxy (**HTTP** ou **SOCKS5**) e informe `endereço:porta` (padrão: `103.237.102.191:11111`).
2. Ao clicar em **Iniciar Discord**, o app fecha qualquer instância ativa do `Discord.exe`, ativa temporariamente o proxy do usuário no Windows por **20 segundos** e abre o Discord.
3. Ao final da contagem regressiva de 20 segundos, o app restaura automaticamente a configuração anterior de proxy do Windows e fecha sozinho — o Discord continua aberto na sua conexão direta com o Screen Share liberado.

## Recursos

- **Sem instalação e sem precisar de Administrador:** arquivo `.exe` único (~600 KB).
- **Detecção automática do Discord:** encontra o `Discord.exe` em execução ou em `%LOCALAPPDATA%`, `%ProgramFiles%`, `%ProgramFiles(x86)%` e `%ProgramData%`.
- **Salva seu proxy:** guarda o último proxy usado em `proxy.txt` ao lado do executável.
- **Interface limpa:** janela compacta com tema claro/escuro no estilo Cutia UI.

## Como Usar

1. Baixe `discord-proxy-launcher.exe` na aba [Releases](../../releases).
2. Abra `discord-proxy-launcher.exe`.
3. Selecione **HTTP** ou **SOCKS5**, informe o proxy (ou mantenha o padrão) e clique em **Iniciar Discord**.
4. Aguarde a contagem de 20 segundos — a janela fecha sozinha ao concluir.

## Compilar do Código-Fonte

Requisitos: [Rust](https://rustup.rs/) (toolchain MSVC no Windows) + Windows 10/11 SDK (`rc.exe` para embutir o ícone).

```powershell
cd launcher
cargo build --release
```

O executável compilado será gerado em `launcher\target\release\discord-proxy-launcher.exe`.
