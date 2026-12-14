# 在同一个终端里连续执行命令

[English](sessions.md) · [手册首页](README.zh-CN.md)

如果你希望第二条命令还能用第一条命令设置的变量或工作目录，可以在运行中的沙箱里打开一个 Shell 会话。以下示例在你的电脑上用 Bash、`goldenhoop` 和 `jq` 操作，需要目标沙箱的 `read` 和 `execute` 权限，镜像里要有 `/bin/sh`。

先[连接服务](clients.zh-CN.md#connect)，用 `goldenhoop profiles` 确认运行环境支持 `shell_sessions`。还没有沙箱时，先[创建测试沙箱](getting-started.zh-CN.md#first-sandbox)。

<a name="start"></a>

## 在控制台打开终端

在运行中的沙箱旁点 **终端**。出现「已连接 · PTY」时，可以使用来宾 Shell 提供的 Tab 补全、方向键和 Ctrl+C。工作目录和环境变量会保留在同一会话中。只支持逐条执行的环境会显示「独立命令」。关闭终端会请求取消当前会话，沙箱仍然运行。

浏览器按顺序合并排队的按键，通过编号核对送达结果，并显示远端输出。遇到无法确认送达的输入时会暂停，请先检查上一步结果。

## 打开会话并检查进程

```bash
read -rp 'Sandbox ID: ' sandbox
session=$(goldenhoop session-create "$sandbox" -- /bin/sh | jq -er '.execution.id')
goldenhoop session-get "$session" | jq '.execution | {id, state}'
```

等到 `state` 变为 `running` 再发输入。`session` 是这个进程的执行 ID。默认目录是 `/workspace`，默认超时为 300 秒，创建时可以用 `--timeout` 调整。会话运行期间，同一沙箱里的其他命令可能排队，文件操作可以继续。

<a name="input-control"></a>

## 发两次输入并读取结果

输入、调整窗口和关闭输入共用一串从 1 开始的序号。下面的命令会在每次确认送达后再发下一条，最后关闭标准输入，让 Shell 正常退出。

```bash
printf '%s\n' 'value=41' | goldenhoop session-write "$session" 1 - &&
  printf '%s\n' 'echo "$((value + 1))"' | goldenhoop session-write "$session" 2 - &&
  goldenhoop session-close-input "$session" 3
```

`applied` 表示输入已送达。用事件流查看输出，再看进程的实际退出结果。

```bash
goldenhoop session-events "$session" --after 0 > events.jsonl &&
  jq -jr 'select(.kind == "stdout") | .data.data | @base64d' events.jsonl
goldenhoop session-get "$session" | jq '.execution | {state, exit_code, cleanup}'
```

应当看到 `42`，以及 `state=succeeded`、`exit_code=0`、`cleanup=complete`。这表示会话进程及其子进程已经清理完，沙箱还可继续使用。

<a name="actual-terminals"></a>

## 需要交互式终端时

运行环境还要支持 `pty`。下面创建一个伪终端，调整为 40 行、100 列，再向 Shell 发送 `exit`。

```bash
terminal=$(goldenhoop session-create "$sandbox" --pty -- /bin/sh | jq -er '.execution.id')
goldenhoop session-resize "$terminal" 1 40 100 &&
  printf 'exit\n' | goldenhoop session-write "$terminal" 2 -
goldenhoop session-events "$terminal" --after 0
```

伪终端把标准输出和错误合成一条输出流。退出时发送程序自己的退出命令，或用 `goldenhoop cancel "$terminal"` 取消。`session-close-input` 仅适用于前面的管道会话。

用完专门为此创建的测试沙箱后，先保存工作成果，再执行 `goldenhoop delete "$sandbox"` 释放沙箱。

## 断线后如何接着用

- **读取输出时断线**，用 `session-events` 的 `--after` 传入最后收到的事件 `sequence`。输出序号和输入序号各自计数。断开观察连接后，进程仍受会话和沙箱到期时间限制。
- **发送后没收到回执**，例如第 2 次输入，先运行 `goldenhoop session-receipt "$session" 2`。相同序号和内容会返回原回执，跳号或换内容会产生冲突。
- **回执为 `unknown`**，进程可能已收到部分输入。先核对输出和工作成果，必要时运行 `goldenhoop cancel "$session"` 并检查清理状态。服务会拒绝继续写入。
- **达到限额**，每个会话最多接受 1024 次控制操作，单次输入最多 64 KiB，累计最多 1 MiB。大段脚本可先上传为文件，再在 Shell 内运行。
