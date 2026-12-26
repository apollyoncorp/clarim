# Clarim

[English](README.md)

Fale em voz alta com os agentes de programação que você já tem abertos. Cada agente é um rosto pequeno que flutua na tela, com nome, foto e voz próprios. Toque no rosto, fale, e a resposta volta falada. Cada rosto é um chat seu de verdade, no Claude Code, no Codex, no Muse Code ou no Orca, então nada começa do zero.

![Dois momentos da mesma tela: você pergunta à Ada quantos testes estão falhando, e a Ada responde.](docs/clarim.png)

O Clarim não é um assistente e não tem modelo próprio. Ele leva a sua fala até um chat e lê a resposta.

**Situação:** no começo. Foi feito e testado em um Mac com chip da Apple. Existe código para Windows, que ninguém usou ainda. Não há versão para Linux.

## O que fica no seu computador

| | Onde |
|---|---|
| A sua voz | Vira texto aqui, com o Whisper. A gravação fica só na memória e some depois disso |
| A resposta lida em voz alta | Feita aqui, com o Supertonic ou o Kokoro |
| Vozes com nome da Microsoft (`pt-BR-…Neural`) | Só se você escolher uma: o texto a ser lido vai para a Microsoft |
| As mensagens | Vão para o aplicativo do chat, como se você tivesse digitado |

O `~/.clarim/clarim.log` guarda o que aconteceu e quando, nunca o que foi dito.

## Instalar (macOS)

É montado para o macOS 13.4 ou mais novo, e só foi usado no macOS 27 com chip da Apple. Você precisa do [Rust](https://rustup.rs), das ferramentas de linha de comando do Xcode e do `cmake`.

```sh
git clone https://github.com/apollyoncorp/clarim
cd clarim
./bundle.sh
export PATH="$PWD/target/Clarim.app/Contents/MacOS:$PATH"
clarim-hub models
open target/Clarim.app
```

O `models` baixa os modelos uma vez, cerca de 1 GB, e confere cada arquivo. Eles ficam em `~/.clarim/models`. A linha do `export` vale só para aquele terminal. Para manter o comando, escreva a linha no perfil do seu shell, com o caminho inteiro.

## O primeiro agente

Em um terminal, na pasta de um projeto:

```sh
clarim-hub claude --as Ada
```

É o Claude Code que você já tem, com a sua conta e os seus ajustes, e um rosto chamado Ada aparece na tela. O que você escreveria depois de `claude` vai depois do nome. Na próxima vez, o mesmo comando passa o rosto para o chat novo.

## Chats que já estão abertos

```sh
clarim-hub chats
clarim-hub add "Ada" codex 0199f3c2-… local-F4
```

O `chats` mostra o que está aberto: se pode receber mensagem agora, o aplicativo, a sessão, a pasta e o nome. As vozes deste computador vão de `local-M1` a `local-M5` e de `local-F1` a `local-F5`. A foto é opcional: `~/.clarim/photos/<id>.jpg`.

Codex, Muse Code e Orca não precisam de mais nada. O aplicativo do Codex segura para si cada conversa que abre: para falar com uma delas, encerre esse aplicativo antes. No Orca, o agente precisa estar aberto como chat, não como terminal. Um chat no aplicativo do Claude precisa do mod, que deixa o chat receber a sua fala:

```sh
claude plugin install clarim --marketplace apollyoncorp/clarim
```

## Usar

- **Toque** no rosto, ou Option e o número dele, e fale. Outro toque envia. Sem ele, a mensagem sai sozinha depois de dez segundos de silêncio.
- **Segure**, e a mensagem sai quando você solta.
- Falar com qualquer um silencia quem está falando.
- Você pode mudar de ideia enquanto o agente trabalha. No Claude Code e no Codex, o que você diz chega a ele entre dois passos da tarefa, e não depois do fim.
- O menu liga e desliga os textos, a leitura em voz alta e a chamada pelo nome. A chamada pelo nome escuta o tempo todo e começa desligada.

O Clarim segue o idioma do sistema. Para escolher outro, escreva `"language": "pt"` em `~/.clarim/settings.json`. A tela fala português e inglês.

Em um Mac cujo teclado escreve um símbolo como @, # ou [ com Option + número, as teclas são Control + Option + número. Para escolher outras, escreva `"keys": "Ctrl+Alt"` no mesmo arquivo e abra o Clarim de novo.

Se ele erra nomes que você usa muito, de produtos ou pessoas, escreva cada um no mesmo arquivo: `"words": ["Kubernetes", "Yara"]`. Deixe a lista curta, só com nomes.

Para um agente falar mais rápido ou mais devagar, escreva `"rate"` dentro de `"voice"`, em `~/.clarim/agents.json`. O número é em porcentagem: `20` é um quinto mais rápido. As vozes deste computador vão de `-30` a `40`.

## Remover

Feche o Clarim (`killall clarim`), apague o `Clarim.app` e a pasta `~/.clarim`, que também guarda os modelos, e rode `claude plugin uninstall clarim`. Os seus chats não mudam. Se você montou com `CLARIM_KEEP_KEY=1`, o começo do `sign.sh` diz como tirar a chave.

## Agentes conversando entre si

O `clarim-hub mcp --agent <id>` é um servidor MCP com que um agente manda recado a outro e lê a resposta.

## Segurança

- O recado de outro agente, ou de um programa pelo `clarim-hub send`, começa dizendo quem mandou e que não é você. No terminal, no Codex, no Muse Code e no Orca, esse texto é a única diferença para uma mensagem digitada por você.
- Todo chat é avisado de que fala não aprova publicar, juntar código, apagar, gastar nem enviar. Isso é uma instrução para o modelo, não uma trava: as permissões de cada aplicativo continuam decidindo o que ele pode fazer.
- A porta local só atende em 127.0.0.1 e pede uma senha que só o seu usuário consegue ler. Um programa que você roda também consegue, e pode escrever nos chats que estão no Clarim.
- A mensagem para o Orca passa pelo comando `orca` dele, então a lista de processos mostra o texto enquanto ela é enviada.

Para avisar sobre um problema: [SECURITY.md](SECURITY.md).

## Desenvolver

```sh
cargo test --release
```

O `hub/` tem tudo o que não é tela. O `floor.rs` decide quem fala e quem ouve, sem microfone nem relógio dentro, e por isso as regras dele são testadas com milhares de conversas inventadas. O `desktop/` é a janela, em Tauri. O `mods/clarim/` é a peça que entra no chat do Claude.

Para testar com chats de verdade e sem som, `cargo run --release --example person` faz o papel da pessoa: cada linha digitada, como `{"id": 1, "to": "ada", "text": "oi"}`, é o que foi dito, e a resposta volta em outra linha. Dê uma pasta própria com `CLARIM_HOME`, para não mexer nos seus agentes.

## Licença

[MIT](LICENSE). O que o Clarim usa de outros projetos está em [THIRD-PARTY.md](THIRD-PARTY.md), cada um com a sua licença.
