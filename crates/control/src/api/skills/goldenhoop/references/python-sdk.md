# Python SDK

先在客户端导入已受信任的 goldenhoop 包。需要与服务匹配的版本。GOLDENHOOP_ENDPOINT、GOLDENHOOP_API_TOKEN 由运行环境提供，私有证书可设置 GOLDENHOOP_CA_FILE 指向已核验的 PEM。

```python
from goldenhoop import GoldenHoop

with GoldenHoop.from_env() as gh:
    report = gh.capabilities()
    with gh.sandboxes.create(environment="python") as box:
        result = box.run(["python3", "--version"])
        assert result.execution["exit_code"] == 0
        print(result.stdout.decode())
```

复用指定实例用 gh.sandboxes.connect(id)。退出借用句柄只断开。上传用 box.upload("input.xlsx", data)，下载用 box.download("output.xlsx")。数据文件以 bytes 传输，不把令牌传给任务。

异步代码用 AsyncClient.from_env()，await client.create_environment(name, key)，await client.wait_operation(receipt["operation"]["id"]) 后检查 client.sandbox，再使用 await client.run(sid, Command([...]))。finally 里终止自建资源并确认回收。

桌面用 Desktop.create(client=gh) 或 Desktop.connect(workspace_id, client=gh)。launch、screenshot、press、click、double_click、scroll、drag、hibernate、resume 均需要当前绑定。

对指定请求键的创建，检查 `sandbox.owned`。重放和接入已有沙箱只借用资源。等待中断后用异常的 `sandbox_id`、`operation_id` 找回任务。异步低层调用只对确认由自己新建的实例执行自动回收，检查回执的 `admission` 是否为 `new`。

## 远程开发

新版本可使用 from goldenhoop import Development。通过 Development(client, workspace_id).open() 打开指定项目，workspace.run(["python3", "test.py"]) 在沙箱内运行并保存成功版本。没有调用此接口时不要运行本地项目命令。工作目录使用 /workspace/project，目录外文件不属于项目源代码。需要传输本地目录时只能使用经用户确认的文件清单。

## 统一沙箱

已授权新建且服务提供 sandbox_launch 时可用以下写法，异步客户端对相同方法加 await。重试时复用原始 launch_key。

```python
binding = client.launch_sandbox("python", key=launch_key, persistence="files")
current = client.sandbox_binding(binding["id"])
if current["state"] == "running" and current["sandbox_id"] == binding["sandbox_id"]:
    box = client.sandbox(current["sandbox_id"])
```

使用 `client.set_sandbox_variables(current, {"MODE": "test"}, expected_revision=revision)` 修改后续进程变量。项目保存用 `client.sandbox_action(current, "save")`。收到其他代数时先确认目标。

使用已安全配置配对凭据的客户端时，调用 `current = client.agent_connect(logical_id)`。用 `current["binding"]["sandbox_id"]` 运行命令。保存时调用 `current = client.agent_save(current, key=request_key)`，核对版本增加一次。异步客户端使用相同方法并加 await。不要把本机凭据复制到远程项目。

QEMU 使用 `client.sandbox_catalog()` 中的已发布环境名。例如 `client.launch_sandbox(name, key=request_id, desktop=True, persistence="temporary")`。已有版本 UUID 时也可调用 `client.launch_qemu(version_id, key=request_id, desktop=True)`。不要在程序中固定服务 IP 或密钥。
