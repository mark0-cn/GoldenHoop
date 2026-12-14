# TypeScript SDK

Node.js 客户端使用与部署相匹配的 @goldenhoop/client。使用可信系统证书，必要时在 Node 启动前配置 NODE_EXTRA_CA_CERTS。

```ts
import {Client} from "@goldenhoop/client";
const client = new Client(process.env.GOLDENHOOP_ENDPOINT!, process.env.GOLDENHOOP_API_TOKEN!);
const tasks = await client.capabilities();
await client.withEnvironment("nodejs", async box => {
  const output = await client.run(box.id, {argv:["node", "--version"]});
  if (output.execution.exit_code !== 0) throw Error("task failed");
});
```

需要保留环境时调用 createEnvironment(name, key)。检查状态后使用 uploadResumable、downloadFile、createSession、sessionControl、sessionEvents。新任务需要独立幂等键。原有目标使用 sandbox(id) 或 connect(workspaceId)，不要当作临时资源销毁。
