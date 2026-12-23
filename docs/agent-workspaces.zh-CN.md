# Agent 工作区

[English](agent-workspaces.md)

使用统一工作台时，先[配对一个沙箱](#pair-agent)。手动接入 SDK 时，在[客户端设置服务地址和令牌](clients.zh-CN.md)。想让助手直接操作沙箱，先[连接 MCP](#接入-mcp)。要写自己的应用，可以跳到 [TypeScript 示例](#typescript)。要给沙箱预装工具，在运行 Docker 的 Linux 服务器上[准备模板](#准备环境模板)。

请按服务版本选择 CLI 和 SDK。下文的“客户端”指运行应用的电脑，可以是 Windows。构建镜像和调整桌面联网权限要在服务器上操作。

已有 QEMU 系统盘时，先[查看导入条件和保存方式](#qemu-disks)。管理员可以先做本地检查，不需要上传磁盘。

## 团队协作

在左侧选择现有项目，或点 **新建项目**。项目首页会显示你的待办、运行环境和最近构建。常用项目可在 **项目设置** 中加星。复制项目、版本或任务链接只提供定位，接收人仍要有相应权限。个人空间保留原有授权。

**超级管理员查看所有项目**。左侧 **全部团队项目** 和 **全部项目** 都列出全站在用及已归档的团队项目。可按项目名或负责人搜索，打开后查看成员、镜像、实例数和存储统计。未加入的项目标为 **平台查看**。管理员仍可分配镜像，查看项目不会新增成员关系，也不会授予文件访问、运行沙箱或删除项目的权限。回收站单独列出保留期内的已删除项目，由原负责人恢复。个人空间仅向本人显示。

### 用项目管理镜像

1. 平台管理员进入 **环境库 → 平台镜像**。对受限的 Windows 仅桌面版本，先试用并清理账号、密钥和自动登录配置。点 **分配镜像到项目**，选择项目、版本和授权上限。分配只新增引用，多个项目可共用同一只读基础盘。
2. 项目负责人打开 **环境库 → 项目镜像** 或 **成员与权限**。勾选多个版本，点 **批量授权**。可按角色、成员组或个人设置。横线表示只有部分版本具备该权限，未改动的选项保持原状。勾选快照会同时勾选使用，取消使用会收回快照权。个人限制优先。长期再授权不能转授自己没有的权限。
3. 点 **邀请成员**，选择已激活的账号和分组角色。新成员默认只读。账号还需要平台开发权限才能启动环境。按成员点 **查看权限** 可核对最终结果。开发、测试和维护角色的共享、发布和处理测试权限可由负责人调整。
4. 维护权限允许修改本项目的默认启动规格。具备使用、快照和维护权限的成员可提交关机工作盘作为待审新版本。制作版本会完整复制和校验系统盘。新版本须重新审核和授权。移除项目引用不删除基础盘。停用前须检查其他项目和保留资源。
5. 普通成员只在当前项目使用获准版本。**申请使用** 和 **申请快照** 提交给项目管理人员。即使拥有快照权，独立数据盘也不支持运行中整机原生快照。保存配置模板时，逐项确认要带入的普通变量和命令。共享配置不会授予镜像、文件或凭据访问权。

### 交付一个构建

在 **存储 → 文件与制品** 选定版本，点 **提交测试** 或 **创建测试任务**。选择从模板新建环境及人工测试或文件校验，再指定测试负责人。领取人核对目标、网络、输入和收集内容后点 **领取并启动**。系统按领取人的权限和配额开机。已有实例的测试可以转交判定，桌面控制权仍归使用人。报告里可查看每个目标的结论、输出和失败原因，并只重试失败项。

- 在运行中的 Windows 沙箱点 **共享** 可限时共享只读画面。对方需要相应的镜像权限。停止、换代、到期或撤销后无法继续读取。共享前请隐藏敏感信息。
- 独立数据盘在 **存储 → 沙箱数据盘**。点 **打开文件** 可新建文件夹、拖入、下载、另存、重命名和删除。仅删除空文件夹。共享会先保存所选文件版本。文件服务要求 Windows 客体代理、Windows PowerShell 和 WMI 能识别挂载卷。关机后先启动桌面。系统不会把数据盘操作改发到公共桌面。
- 负责人可在 **项目设置** 中改名、配额管理、移交、归档或删除项目。删除前检查未完成任务、上传、活动实例和保留盘。需要先移交或处理阻塞资源。**全部项目 → 回收站** 默认保留 30 天。恢复后请重新邀请成员和分配权限。旧共享链接、自动化授权和已撤销的个人授权不会恢复。

### 使用客户端

`goldenhoop workflow team <项目ID>` 查询当前角色，`goldenhoop workflow catalog <项目ID>` 查看实际可用环境。Python 和 Rust 客户端使用 `project_team`、`project_catalog`、`team_change` 和 `test_submit`。TypeScript 使用对应的小驼峰方法。团队变更需提供所读修订号和稳定的请求键。发生冲突后重新查询并核对差异。项目启动请求必须明确使用 `storage.space`，即使没有附件也要填写。普通服务密钥、已配对的实例令牌和流水线令牌均受服务端授权范围约束。

<a name="project-storage"></a>

## 从开发沙箱到测试环境

**存到项目** 完成后仍停留在原页面。要把特定版本交给同事，在 **存储 → 文件与制品** 选一个或多个文件，点 **共享**，选择已激活的账号。项目负责人、获授权的角色或已通过共享申请的成员可共享指定版本。对方在 **我的文件 → 收到的共享** 中下载，有写入权限时还可以另存。你在 **我共享的** 撤销后，对方即失去该引用的访问权。已下载或另存的独立副本仍会保留。删除原文件版本或原版本过期也会终止共享。

在 **任务中心** 将鼠标移到失败状态上或用键盘聚焦，可查看失败原因。点状态打开全部目标的报告。

**快速开始。** 在左侧选择或新建团队项目。打开开发沙箱的文件面板，选择 **存到项目**。给编译结果填写构建版本和代码提交号，或者对已存文件选择 **详情 → 发布为制品**。每个版本都有独立 ID 和校验值，重命名不会改变文件内容。默认的 **我的文件** 仅供自己使用。

1. **发送到已有机器。** 选中文件，点 **发送到沙箱**，勾选一个或多个运行中的目标。也可从 **沙箱 → 文件** 选择存储文件。控制面直接分发并核对内容。已运行的沙箱不会因分发任务而被自动释放。原有制品可在文件列表下方导入。
2. **启动时带入文件。** 新建沙箱，展开 **项目文件与快照**，选择项目、输入文件和停止前要收集的输出。沙箱启动完成后，到 **任务中心 → 分发与测试** 确认送达再使用。停止前若未能取回指定文件，先修正文件名或解除关联。实例自然到期不会等待你整理文件。
3. **测试多个版本。** 选中同一个构建，点 **测试**，勾选现有环境或模板。新建的环境默认离线。并行数量留空时按可用资源调度。任务保存在服务器，网络断开后可以重新进入查看。人工测试需要提交结论，自动测试要求受管命令能力。仅桌面 Windows 可选择人工测试或文件校验。文件送达不能证明程序运行成功。
4. **处理失败。** 查看每个环境的命令退出码、日志和输出。保留现场的时间受实例到期时间限制。可以进入桌面、修正输出后重新收集，或对已结束的失败项发起新一轮测试。用 **下载报告** 保存 JSON。原生快照恢复覆盖当前实例在该时刻之后的修改。
5. **管理数据。** 在 **存储 → 快照管理** 集中管理原生快照、关机后的个人磁盘快照和休眠恢复点。原生快照随临时实例回收，个人磁盘快照独立保留，可恢复为新桌面。文件历史在 **项目归档**。支持受管卷的运行时还可从新建沙箱页选择独立数据盘。

### 权限、容量与传输

在文件列表中勾选多个版本，可以批量移动、下载、删除，或 **复制到项目**。源空间和目标空间都需要编辑权。目标副本有独立的文件 ID 和保留期限，原文件不变。跨项目不共享底层数据块。在沙箱的 **文件与存储** 中选择 **发到公共桌面** 或 **存到项目**，勾选文件即可。要自动收集，选择 **停止前保存**，勾选已有文件，或展开填写尚未生成的文件。

在 Windows 仅桌面环境做人工测试时，可选择 **提交人工结论时保存桌面截图到项目**。截图默认关闭。提交前请先隐藏敏感信息。此功能使用 KubeVirt 的截图接口，所需能力不可用时会报告收集失败。测试脚本自行生成的截图或报告可以像普通文件一样列入收集清单。

项目负责人可在 **成员与权限** 中邀请已激活的同事，并选择角色。仅管理员可以按密钥 ID 共享。**编辑成员能看到项目内的日志、测试输出和构建内容**，请勿把秘密写进输入、命令或输出。关联项目不会自动把已有的虚拟机或镜像权限转给成员。撤销成员权限后，新的文件操作和后台任务都会重新检查授权。

在文件列表中查看原始大小和去重后大小。系统在项目内复用相同的 4 MiB 块，上传中断后可使用同一个请求键和原文件续传。上传暂存有效期为 24 小时。文件保留天数只影响之后写入的版本，运行中的输入受保护。逻辑配额按版本计，过期或删除后底层未引用的块由后台延迟清理。Windows 仅桌面的默认收发位置为公共桌面，其他 Windows 账号也能看到。Linux 开发沙箱默认写入 `/workspace/project`。较大的文件在支持的 Linux 开发镜像内暂存分块，需有足够的可写空间。其他运行时仍受对应代理单文件限制。

### 调用与流水线

共享控制面的扩展覆盖 `GET /v1/workflow`、`POST /v1/workflow/{space}`、分块上传与文件下载。先通过现有受信客户端查询项目 ID。写请求必须提供稳定的幂等键。可使用 Rust、Python 同步及异步 SDK 的 `storage_list`、`storage_import`、`storage_upload`、`storage_distribute`、`artifact_publish`、`test_plan_create`、`test_run`、`test_results` 和 `test_retry_failed`。TypeScript 对应方法使用小驼峰命名。项目工具不会扩大已经配对的 Agent 授权。

```bash
goldenhoop workflow spaces
goldenhoop workflow list "$GH_PROJECT_ID"
goldenhoop workflow plan "$GH_PROJECT_ID" plan.json --key "$GH_BUILD_ID-plan"
goldenhoop workflow run "$GH_PROJECT_ID" "$GH_PLAN_ID" --key "$GH_BUILD_ID-run" --wait-seconds 1800
```

在团队项目下保存一个使用新模板、离线运行、成功后自动释放的计划。管理员可在 **任务中心 → 分发与测试 → 我的测试计划 → 接入 CI** 签发专用限时令牌。密钥只显示一次，放到流水线的加密变量中。授权只允许触发这份已审核的计划，可以上传本次输入并查询自己的结果，不能修改命令或登录控制台。若需使用仅限指定成员的 Windows 模板，CI 只允许文件校验且不可指定收集路径。按需撤销令牌。

参见[企业 CI 脚本](../packaging/ci/goldenhoop-test.sh)和 [GitHub Actions 工作流模板](../packaging/ci/goldenhoop-github-actions.yml)。执行机需要受信证书和到服务端的网络。等待模式下所有目标均通过才返回 0，测试失败返回 1，超时返回 2。查询服务失败也会返回非零。请保留任务 ID 以便回查。

<a name="console-accounts"></a>

## 用邮箱登录统一工作台

统一控制面使用 HTTPS 入口。管理员首次选择 **令牌登录**，用安装时的管理员令牌进入 **系统管理 → 账号管理**。普通成员选择 **邮箱登录**。只部署单独实例或旧版网关时，继续使用原访问令牌。

1. 选择 **创建账号** 并输入企业邮箱。系统生成一份只显示一次的临时密码，有效期 24 小时。通过安全渠道交给本人。管理员重置临时密码会立即注销该账号的旧会话。
2. 成员首次登录时设置自己的密码，长度为 15 至 128 个字符。登录后点侧栏底部的邮箱可再次修改。邮箱账号登录后可以在同一标签页刷新。恢复登录需要浏览器允许本站 Cookie 和标签页存储。登录最长 8 小时，刷新不会延长有效期。使用共享电脑时请主动退出。令牌登录需要在刷新后重新输入。
3. 新账号默认为只读。需要创建沙箱、运行代码或连接自己的桌面时，由管理员点 **授予开发权限**，再重新登录。新环境默认离线。开发者可以选择默认白名单或受控公网，管理员可在成员列表按账号限制最高联网权限。账号通过稳定的用户 ID 关联项目，彼此看不到对方的项目。权限变更、停用账号和修改密码都会使旧会话失效。退出登录不会自动停止沙箱。
4. 邮箱登录不授予系统管理、签发密钥或调整联网策略的权限。管理员令牌、API 密钥和 Codex 项目授权的使用方法保持不变。不要把账号密码填入 CLI 或 MCP 的访问令牌字段。

### 按需开启邮件

没有 SMTP 时，管理员可以直接开通账号。选择 **注册与邮件**，输入企业邮箱域名、发信服务器、发件邮箱和授权码。使用 465 端口的 TLS 或 587 端口的 STARTTLS。服务凭据密钥缺失时不能保存授权码。变更服务器或账号时要重新输入授权码。

在 **系统管理 → 账号管理** 中验证发信。

1. 保存设置后点 **测试 SMTP 连接**。这一步只检查连接和认证，不发送邮件。
2. 点 **模板预览** 查看激活和重置密码邮件。正式邮件的链接默认 15 分钟有效，只能使用一次。
3. 点 **发送测试邮件**，输入企业邮箱，选择发信测试或模板样例，核对内容后再发送。收件人无需注册。测试不会创建账号、改密码或生成有效链接。未设置企业域名时只能试发给发件邮箱。
4. 展开 **邮件投递记录**。**已提交** 表示 SMTP 服务器已接受邮件，仍需到收件箱核实。**未发送** 会说明账号未注册、未激活等原因。**发送失败** 时按提示检查发信设置。投递记录仅管理员可见，从最近 100 条账号事件中筛选。连接测试结果在 **登录与账号记录** 中。

确认收件人可以访问统一 HTTPS 地址后，再开启自助注册。只允许精确匹配的邮箱域名，子域名不会自动加入。注册成功后需打开邮件并确认激活。忘记密码时，可在登录页申请重置链接。发信服务暂时不可用时，已激活的账号仍能登录。

<a name="project-work"></a>

## 设置资源策略

管理员进入 **系统管理 → 实例设置 → 管理资源策略**。从 **运行概览 → 管理配额** 也能打开同一个面板。

1. **看可用资源。** 查看最近采样时间和可调度节点数。自动预算会为其他服务预留六分之一的 CPU 和五分之一的内存。桌面、预热实例和其他沙箱共用余下的预算。单台实例还必须能放到一个符合要求的节点上。
2. **选限制对象。** 选择全局、指定用户或指定模板。留空使用自动值或继承全局限制。填 0 会暂停该项新增申请。每个范围分别扣减已用量，取最小余量。例如全局还剩 5 个名额、该用户还剩 2 个、Python 模板还剩 1 个，只要 CPU、内存、存储和节点条件允许，这名用户还可申请 1 个 Python 沙箱。
3. **点保存策略。** 修改立即影响后续申请。降低额度不会终止已有实例或断开查看器。历史版本在下一次成功保存时按规则裁剪，只有本次确实会删除的旧版本才能抵扣占用。若另一位管理员已更新策略，请重新打开面板核对。
4. **回收停用账号的资源。** 选择停用的用户，点 **查看并回收资源**。核对标识和状态，逐项确认删除已停止的工作区或快照。账号重新启用后需要重新分配镜像权限。

普通成员可通过 `GET /v1/sandboxes/catalog` 查询各环境的实际限制和剩余额度。节点数据超过 3 分钟未更新时暂停新分配。可到 **集群与节点** 检查就绪状态、资源压力、路由和存储余量。

自动化管理时，先用 `GET /v1/resource-policy` 读取当前策略。修改完整的 `policy` 对象后，将 `installation_id`、`expected_revision` 和 `policy` 一起用 `PUT` 发回原地址。接口使用毫核、MiB、秒。Python 和 Rust 使用 `resource_policy`、`update_resource_policy`，TypeScript 使用 `resourcePolicy`、`updateResourcePolicy`。较大批次和预热池由新版客户端自动选择工作台接口。一次提交最多 256 个目标，每池目标最多 128 个空闲实例，实际能创建多少取决于当时的余量。原接口仍分别接收最多 16 个和 8 个。

## 把编译和依赖安装移出本机

使用匹配版本的 CLI、SDK 和统一 HTTPS 入口。先检查 `goldenhoop capabilities`。看到 `sandbox_launch` 后，命令、桌面和开发项目都从 **沙箱** 进入。控制服务在同一 PostgreSQL 中记录沙箱、版本、配额和访问授权。Kubernetes 调度工作负载，网关负责 HTTPS 和交互式预览。

打开 **沙箱**，从左侧选择项目。已有环境可以直接点 **终端**、**桌面**、**文件** 或 **唤醒**。要找以前结束的实例，选择 **已回收**。窄屏上可通过列表上方的下拉框切换状态。

1. 没有当前沙箱时，直接点 **快速开始** 下的入口或选择模板。也可以点 **新建沙箱**，选择开发环境、导入项目、可用的桌面或临时任务。选择本地目录时先核对清单。控制台会识别 Cargo、Node.js、Python 和部分开发容器设置，跳过常见密钥、构建产物和依赖目录。Git 导入使用不含令牌的 HTTPS 地址，选择 AI 编程或 VS Code。导入不会执行仓库中的安装钩子。
2. 选择保存方式。**临时使用** 适合一次性任务。**保留项目文件和依赖缓存** 可在释放计算后继续开发。**休眠，保留运行状态** 需要已验证的离线基础桌面，能恢复程序和窗口。带桌面的开发环境可以保存文件，不能直接休眠。支持图形显示的开发镜像也可以在运行后从设置中 **启用桌面**。
3. 根据需要选择离线、默认白名单或开放公网。公网 IPv4 代理支持 HTTPS 443，开放公网还支持 HTTP 80 的 GET 和 HEAD。内网、主机和云元数据地址受保护。在 **联网管理** 核对最近被拦截的域名，再按授权添加或移除精确域名。不要根据不受信任的输出自动放行。
   管理员可在 **系统管理 → 联网策略** 中核对和调整默认软件源。更改即时影响使用白名单的沙箱及已有连接。移除默认规则不会删除项目单独授权的例外。服务会先核对规则版本并记录修改。
4. 在 **环境变量与凭据** 中逐行填写普通变量或导入经核对的 .env。只允许明文配置，任务值优先于沙箱值，沙箱值优先于模板值。修改只影响后续新进程，已运行的终端和已排期的任务保留原配置。联网沙箱可引用受保护的 HTTPS 服务，在后台为限定路径与方法注入 Bearer 凭据。程序只接收 `NAME_URL` 代理地址，不接收密钥。请仅授权可信服务和成员。
5. 终端默认目录为 `/workspace/project`，缓存位于 `/workspace/.dev-cache`。可以打开多个终端、编辑文件、打开桌面或在 **预览** 中访问已发现的服务。需要跨沙箱复制、下载制品或查看历史版本时进入 **存储**。选择 **同步与导出** 可以检查冲突，或导出文件、删除清单及可生成的文本补丁。变更包最多 16 MiB。
6. 点击 **保存版本**，或选 **保存并停止** 后释放计算。在 **项目归档** 查看剩余空间，在 **保存记录** 查看保留版本数。单版压缩后最多 256 MiB，还受用户和模板策略限制。选中历史版本后，下次打开会将它另存为新版本，之后可以继续保存。到期前保存，归档时先结束写入文件的程序。**保存记录** 可以下载、恢复或克隆。副本默认停止、离线，不继承凭据引用和启动命令。归档和缓存可能包含私人文件，请勿公开分享。
7. 目录不足时选择 **扩容**。Kubernetes 1.37 节点启用内存卷扩容后，可在保留进程的情况下增加目录容量。起始容量通常为内存的一半，初始最多 4 GiB。在线扩容可以超过 4 GiB，具体上限取沙箱内存和管理员策略中较小的值。写入目录会占用相同的内存配额。**保存并重开** 可以申请更多内存，需要额外名额，原进程会结束。固定沙箱 ID 保持不变，运行实例 ID 更新。
8. 选择 **连接 Agent**。使用[设备配对](#pair-agent)授予保存权限，或者只给当前运行实例签发短期密钥。只绑定运行实例的密钥在重开后需要重新授权。私有证书可用 `GOLDENHOOP_CA_FILE` 指定。

```bash
goldenhoop sandbox catalog
goldenhoop sandbox launch python --keep files --key "$REQUEST_KEY"
goldenhoop sandbox list
goldenhoop sandbox binding "$LOGICAL_ID"
goldenhoop mcp --sandbox "$SANDBOX" --config
```

`REQUEST_KEY` 是一次申请使用的唯一键。相同参数重试时保留该键。把返回的 `id` 作为 `LOGICAL_ID`，把当前的 `sandbox_id` 作为 `SANDBOX`。终端、文件和任务均针对当前运行实例。

```python
from goldenhoop import Client, Sandbox

with Client.from_env() as client:
    sb = Sandbox.create("python", client=client, name="reports", persistent=True,
                        desktop=True, cpu=2, memory="2GiB", network="offline")
    print(sb.id)
    sb.files.upload("demo.py", b"print(6 * 7)\n")
    result = sb.exec(["python3", "demo.py"])
    assert result.execution["exit_code"] == 0 and result.stdout.strip() == b"42"
    sb.stop()
```

下次用 `Sandbox.connect(固定ID, client=client)` 连接并调用 `resume()`。可休眠桌面支持 `hibernate()`。在支持图形的开发环境中用 `enable_desktop()`，通过 `desktop.open()` 取得一次性查看地址。不要打印或分享该地址。旧服务只公布 `dev_workspace` 时，可以继续使用以下命令。

```bash
goldenhoop dev new reports --environment python --network allowlist
goldenhoop dev run "$WORKSPACE" -- python3 -c 'print(6 * 7)'
goldenhoop mcp --workspace "$WORKSPACE" --config
goldenhoop dev resize "$WORKSPACE" "$SANDBOX"
# 例如，给已有 2048 MiB 内存的沙箱把工作目录从 1024 MiB 扩到 1536 MiB。
goldenhoop dev resize "$WORKSPACE" "$SANDBOX" --workspace-mib 1536
goldenhoop dev close "$WORKSPACE" "$SANDBOX"
```

Python 的 `workspace.capacity()` 查询实测容量，`workspace.resize(1536)` 等待在线扩容，`workspace.expand(4096)` 明确要求重开并增加内存。Rust 使用 `dev_workspace_capacity`，TypeScript 使用 `developmentCapacity`。查询进度时省略目标数值。只有节点实测的 `workspace_mib` 等于 `requested_mib` 才表示已生效。超时后请再次查询。

将 `WORKSPACE` 和 `SANDBOX` 设为打开操作返回的工作区 ID 和本次沙箱 ID。MCP 的 `dev_run`、`dev_write` 会在操作后保存。网络策略和归档按创建者密钥隔离，密钥轮换或过期前请导出重要文件。

Python 客户端可先用 `source_manifest(path)` 检查 Git 工作树的待传文件。确认后再用 `Development(client, workspace_id).open()` 和 `workspace.push(path, approved=manifest)` 上传。它包含未提交的修改和未被忽略的新文件，跳过常见凭据、依赖和输出目录。文件级增量传输会报告双方冲突，删除需明确允许。用 `workspace.export_changes(new_path)` 导出到新目录核对，源目录不会被覆盖。自动识别支持 Cargo、Node、Python 清单和声明式 devcontainer JSON 中的镜像提示与非敏感环境变量，不执行仓库提供的初始化命令。旧版 Rust 环境可用 `workspace.cargo_locked("test")` 按已有 Cargo.lock 校验 crates.io 依赖，再离线编译。项目需要与实际 Rust 工具链兼容。

## 使用 CSI 数据盘的项目

本节对应开发分支。先确认服务和客户端都包含任务接口，再在控制台选择 **存储 → 持久卷 → 新建项目**。如果没有可选环境，请先核实运行时已启用受管卷。Kubernetes 上的 gVisor 需要[准备 CSI 存储](kubernetes-managed-volumes.zh-CN.md)。

1. 选择已登记的镜像和数据盘。新建盘会占用持久存储，关闭计算不会删除它。
2. 点击 **启动工作区**，项目终端默认进入 `/workspace/volumes/project`。把长期文件保存在这里。工作区其他目录、进程和临时文件不随项目盘恢复。
3. **更多 → 邀请成员** 可签发本次沙箱的限时密钥。执行权限允许程序修改文件。成员权限不会自动转移给下一次启动的沙箱。
4. 在 **存储 → 文件与制品** 浏览结果或复制到另一工作区。关闭计算前等待复制校验结束。同一项目盘必须先解除原挂载再重新打开。

在沙箱设置中选 **保存为模板**，将环境配置保存到个人或团队模板。保留的版本数由资源策略决定。模板不含项目文件或凭据引用。发布前请核对普通变量和启动命令。团队名称和执行者标签用于统计，不承担访问控制。需要组织隔离时，给每个组织配置独立命名空间、安装身份、数据库和对象前缀。运行 `goldenhoop workspace tenant-plan --help` 查看 gVisor 命名空间、资源配额和只读观察组的清单参数。先审查输出，再由管理员应用。估算预留费用可运行 `goldenhoop workspace usage --core-hour 0.15 --gib-hour 0.02`，单价由你提供，结果不含存储费和普通沙箱。

## 提交任务与人工接管

**任务中心** 可以一起查看命令作业和系统盘任务。当前页支持搜索和状态筛选。接口为 `GET /v1/workbench/tasks?limit=50`，将响应中的 `next_cursor` 原样用作下一页的 `after`，为空时停止。任务包含类别、ID、状态、时间和相应的作业或磁盘记录。只绑定运行实例的密钥看不到个人系统盘任务。排除故障后，用原授权账号调用 `POST /v1/disk-tasks/<id>/retry` 恢复处理。来源盘或运行代次已变化时需重新确认。

在 **批量执行** 中选择正在运行的实例。每个目标单独提交、审批并记录执行结果，批次 ID 只用于筛选。失败项可在后台操作中用原请求键单独重试。可按页导出筛选后的任务状态和历次执行结果。

控制台 **任务中心 → 新建任务** 可以选沙箱、填写命令、设置时间、次数、优先级和审批条件。页面命令使用沙箱内的 `/bin/sh`。提交前核对命令，不要粘贴令牌或密码。需要审批时，管理员在 **查看任务 → 查看命令** 核对原始参数后批准。优先级只影响任务中心的调度。默认不会打断正在运行的任务。允许让出资源时，同一提交者在同一沙箱内的更高优先级任务可以请求取消当前任务，确认终态后才开始下一项。

任务保存在服务器。关闭页面后会继续运行。每次成功结束后才开始下一次间隔计时，最短 60 秒，最多 100 次。沙箱到期、权限失效、任务失败时不会自动无限重试。任务详情可查看各次的排队、运行时间和执行输出，或导出不含命令正文的时间轴。

保存以下内容为 `job.yaml`，用实际沙箱 ID 设置 `SANDBOX`。服务端要求沙箱已在运行。网络中断时保留原请求键。

```yaml
title: 检查解释器
project: reports
agent: assistant
command:
  argv: ["python", "--version"]
  timeout_seconds: 60
runs: 1
```

```bash
goldenhoop workspace submit "$SANDBOX" job.yaml --key reports-check-1
goldenhoop workspace jobs --sandbox "$SANDBOX"
```

每天运行的任务可用 `goldenhoop workspace schedule-plan --help` 生成 Kubernetes CronJob。它引用已有的 ConfigMap（键 `job.yaml`）和 Secret（键 `GOLDENHOOP_ENDPOINT`、`GOLDENHOOP_API_TOKEN`）。使用包含同版 CLI 的固定摘要镜像。受信任的提交程序每次运行 `goldenhoop workspace run-once python job.yaml`，申请新环境，观察结果并确认回收。命令不得依赖上一次的临时目录。

云电脑运行时选择 **人工接管**，由管理员连接桌面。接管会暂停新的自动化命令、终端输入和定时派发，并使成员密钥的桌面连接退出。已启动的程序仍会运行。完成后点击 **交还 Agent**，或等保留时间结束。休眠恢复后的新沙箱需要重新确认接管状态。

## Git、文件和事件

在线导入需要沙箱中有 Git 且网络允许访问目标仓库。只使用不含令牌的 HTTPS 地址。私有仓库也可在可信客户端先检出，再导入已提交的 HEAD 文件树。先确认树中没有不应传入的文件。本地凭据和 Git 配置留在客户端。沙箱需要 Git、tar、shell、`sha256sum` 等基础工具，目标目录不得已存在。

```bash
goldenhoop workspace import "$SANDBOX" . --destination repo
goldenhoop workspace diff "$SANDBOX" changes.patch --directory repo
goldenhoop workspace upload "$SANDBOX" input.zip input.zip
goldenhoop workspace download "$SANDBOX" output.zip ./output.zip
```

持久盘的目录可换成 `volumes/project/repo`。导出的二进制补丁只包含已跟踪文件的变更。可用下方命令在可信客户端的独立 Git 索引中检查补丁。把 `SOURCE_COMMIT` 设为导入时返回的提交，`REPO` 为 GitHub 的 `所有者/仓库名`。默认不发布。

```bash
goldenhoop workspace review-patch . changes.patch --repo "$REPO" --base-commit "$SOURCE_COMMIT"
```

先查看补丁正文和变动文件清单，确认内容和目标仓库都符合预期。只有显式追加 `--publish --approved-sha256 "$REVIEWED_SHA256"` 才会推送新分支并通过本机 GitHub CLI 建立草稿 PR。基线已变、分支已存在、涉及受保护路径时会停止。若分支已推送而 PR 创建失败，先到仓库检查该分支。

普通接口单文件上限仍为 16 MiB。上述 CLI 大文件命令按 8 MiB 分块，最多 1 GiB。重试须保持沙箱、源文件和目标路径不变，完成时核对 SHA-256。分块占用额外磁盘并消耗命令次数。下载不会覆盖已存在的目标文件。

用 Python SDK 的 `python -m goldenhoop.job_events --checkpoint ./deliveries.db` 转发任务状态。先在客户端私下设置 HTTPS 地址 `GOLDENHOOP_WEBHOOK_URL` 和独立的至少 32 字节签名密钥 `GOLDENHOOP_WEBHOOK_SECRET`。接收方对时间戳、英文句点和原始正文连成的字节计算 HMAC-SHA256，校验 `X-GoldenHoop-Signature`，限制 `X-GoldenHoop-Time` 的时间偏差并按 `Idempotency-Key` 去重。收到 2xx 后才记录进度。转发器轮询最新状态，短时间内多次变化可能合并。不会转发命令、输出或 API 密钥。

Python 兼容入口为 `from goldenhoop.compat import Sandbox, Daytona`。支持常见的创建、命令、文件和删除调用，使用本服务的配置和权限。仅支持工作区文件路径。完整能力请用原生 SDK。

<a name="qemu-disks"></a>

## 用已有的 QEMU 镜像创建沙箱

系统不附带操作系统或业务镜像。所有步骤都在同一控制台完成。**环境库 → 平台镜像** 负责导入和发布，**环境库** 负责创建。是否可以使用终端取决于镜像内的执行服务。

### 先在自己电脑上检查

关闭源虚拟机，选择完整、独立的 QCOW2 或 RAW 系统盘。确认有权使用和复制这份系统，清理用户私钥、账户及个人数据。使用操作系统支持的母版制作流程，核实分发、激活和设备身份。不要直接复制正在运行的系统盘、依赖其他文件的差分盘或包含 TPM 绑定密钥的磁盘。

```bash
goldenhoop qemu inspect ./system.qcow2
```

这条命令只读本机文件，显示格式、文件大小、虚拟容量和 SHA-256。它不发起网络请求，也不证明系统一定可以启动。单独选择 UEFI 或 BIOS 及 SATA 或 VirtIO，保持和源系统一致。使用 VirtIO 前先确认客体已安装对应驱动。

### 为桌面选择联网方式

在 **环境模板** 选择标有 **联网可选** 或预选模式的镜像，点 **使用模板**，在 **保存与网络** 选择联网方式。管理员创建试用桌面或配置草稿时也能选择。选择只影响本次申请，镜像本身和其他用户的配置保持不变。

控制台初始预选离线。管理员可以在 **平台镜像 → 启动规格与镜像详情 → 设置启动规格 → 默认联网方式** 修改当前版本的表单预选。它不会给其他用户增加联网权限。另存为新版本时重新预选离线，API 请求省略 `network` 时仍为离线。

| 联网方式 | 桌面应用可以访问什么 |
| --- | --- |
| 离线 | 新建时不接入网卡。可以在浏览器控制台查看和操作桌面。 |
| 默认白名单 | 通过 HTTPS 访问已批准的完整公网域名。可以在申请时添加域名，也可以在沙箱的 **联网管理** 中查看拦截记录并调整。 |
| 开放公网（受控代理） | 通过域名访问公网 HTTPS，还支持单次 HTTP GET 和 HEAD 请求。请先检查系统中保存的数据和自动登录账号。 |

联网桌面可在 **联网管理** 中切换模式。切换到离线会断开代理连接，保留虚拟网卡。以离线方式启动的桌面没有网卡。要接入网络，临时桌面需重新申请，保留工作盘的桌面可先停止，再修改下次启动的设置。

桌面内使用自动获取的 IPv4 和 DNS，无需手动设置代理。用浏览器打开 `http://network.goldenhoop.test/` 可以检查是否连到内部网关，再访问获准的网站。此检查页不访问外网。专用 DNS 返回网关地址，网关按 TLS 服务器名或 HTTP 主机名检查请求。直连 IP、内网、其他端口、外部 DNS 和 QUIC 不在支持范围。请使用支持 TLS 服务器名称指示的浏览器。

若检查页正常而 HTTPS 显示证书错误，先核对系统时间、浏览器版本和系统根证书。请勿跳过证书验证。仅在管理员[启用桌面联网](helm.zh-CN.md#vm-web)、隔离检查通过且账号具备联网权限时开放。导入试启动、磁盘复制和离线实例不会自动联网。受管镜像中的命令仍使用原有代理。

### 按镜像设置启动规格

管理员可以在 **平台镜像 → 启动规格与镜像详情 → 设置启动规格** 中，为一个版本保存默认 CPU 核数和内存。先用 **创建试用桌面** 确认能进入操作系统。显示通道连接后仍可能出现启动恢复界面。例如，部分 32 位 Windows 镜像使用 4 GiB 时无法启动，可先用 2 核、2 GiB 试开。

试用、从模板申请和准备独立工作盘都沿用该版本的设置。手动填写的字段只覆盖本次申请，正常配额仍然生效。另存新版本时会复制来源规格，之后两者可以单独调整。修改默认值不影响已有实例、磁盘内容和用户授权。

管理员通过 `PUT /v1/qemu/images/{id}/boot-defaults` 提交当前 `sha256`、原值 `previous` 和新值 `boot_defaults`。规格使用 `{"cpu_millis":2000,"memory_mib":2048}`，没有原值时填 `null`。将新值显式设为 `null` 可恢复系统默认。若返回 409，请刷新版本和原值后再试。

### 管理员配置 Windows，再发布给指定用户

先在 **环境库 → 平台镜像** 找到已验证的 Windows 仅桌面镜像，选择 **仅管理员试用**。核对摘要后，管理员可以启动离线副本。此时没有成员获得使用权限。上传分片会释放，已验证的基础盘继续保留。

| 目标 | 操作 | 停止桌面后 |
| --- | --- | --- |
| 检查系统能否登录 | **创建试用桌面** | 丢弃临时修改 |
| 安装软件、调整系统设置 | **创建配置草稿** | 保留独立工作盘 |
| 给同事使用配置好的环境 | **保存为新版本 → 发布给指定用户** | 新版本独立保留，不继承旧授权 |

1. 选择 **创建配置草稿**。填写名称、CPU、内存和使用期限。提交后可离开页面，回到 **沙箱** 查看磁盘准备进度。完成后点 **启动**。
2. 配置系统，保存文件，在 Windows 中正常关机。确认沙箱已停止并释放工作盘。如需从控制台停止，先保存工作，再选 **更多 → 停止并保留磁盘**。
3. 在已停止的草稿旁选 **保存为新版本**，填写能辨识用途和日期的版本名称。复制结束后在 **平台镜像** 找到新版本。可以先用 **创建试用桌面** 验证它。保存不会改变来源盘或草稿。
4. 清理并核查自动登录、个人文件、浏览器会话、证书和业务凭据，确认已满足授权和系统部署要求。普通文件删除仍可能保留可恢复数据。存在疑问时，请改用经过清理的母盘。独立写入层无法隐藏原盘已有内容。
5. 选中核实过的版本，点 **个人授权**。按邮箱查找已启用的开发账号并勾选权限。核对人数后点 **保存授权**。只读账号需先到 **账号管理** 授予开发权限。

| 可以使用 | 可以打快照 | 该成员可执行的操作 |
| --- | --- | --- |
| 否 | 否 | 无法从环境库申请或连接桌面 |
| 是 | 否 | 可启动临时桌面或使用独立项目盘。联网范围由账号策略决定。已保留的个人工作盘仍能使用，不能新建工作盘或创建、恢复快照 |
| 是 | 是 | 可额外选择休眠，或为临时桌面创建原生快照，也可保留工作盘，关机后创建个人磁盘快照 |

取消使用会同时取消快照权限。**个人授权** 只调整当前版本。撤销后活动查看器将在重新核对权限时断开，原有工作盘和快照保留。管理员不能把个人快照直接分发给其他人。普通 API 密钥、Agent 和预热池不能代替被授权账号使用受限版本。

### 停止时保留什么

在 **新建沙箱 → Windows 桌面** 里选择环境模板，核对镜像版本，再选 **停止时**。有多个按系统分组的镜像时，可以先选 **Windows 系统** 缩小范围。也可以在 **环境库** 搜索系统、软件、版本或 ID。点 **使用模板** 后仍可修改配置，确认创建后才会分配资源。选项取决于节点能力和当前版本的授权。

| 我想做什么 | 选择 | 用完后 |
| --- | --- | --- |
| 做一次安装测试 | 删除临时数据 | 停止或到期后回收本次改动和临时快照 |
| 下次接着用同一份代码、依赖或测试数据 | 保留项目盘 | 把文件放进 **GH-Projects** 盘，保存后停止。下次启动挂回同一块盘，系统盘和公共桌面会重置 |
| 下次接着用已启动的程序 | 休眠，保留运行状态 | 到期前点击 **休眠**，等到状态显示 **已休眠**。从沙箱列表或 **存储 → 快照管理** 唤醒 |
| 反复使用装好软件的系统 | 保留工作盘或配置草稿 | 正常关机，再从该系统盘启动 |

选择 **保留工作盘** 或 **配置草稿** 会先复制并校验整个系统盘，可能排队并耗时数十分钟。等待资源、分配或复制期间，在 **沙箱** 或 **任务中心** 点 **取消复制**，确认后等到 **已取消**。清理只针对本次未完成的副本。开始核验结果后不能再取消。快速测试选 **删除临时数据**。独立项目盘与整机工作盘均不支持运行中创建原生快照。

桌面上方显示到期倒计时。在自己的运行中 QEMU 桌面点 **续期**，选择延长时间并确认新的到期时间。单次运行受模板、账号、全局策略和运行时上限约束，最长 24 小时。管理员在 **沙箱 → 全部项目** 可按使用人筛选，查看其他成员的实例状态和资源。保持原控制台登录时，桌面断线会自动重连同一次运行。实例更换或授权失效后需返回列表重新核实。

项目盘是独立的 NTFS 数据盘，默认 16 GiB，按实际写入占用空间。盘符由 Windows 分配。彻底删除沙箱会删除它的项目盘，请先另存重要文件。收发文件默认使用公共桌面。

休眠需要快照权限，保存当前内存、系统盘和设备状态后释放计算资源。直接在 Windows 内关机或等实例到期不会自动休眠。唤醒需要原镜像版本、可用的兼容节点和计算配额。云端网络连接可能需要重新建立。在独立项目盘模式和休眠模式之间切换时，先把需要带走的文件保存到项目空间。

### 把文件拖进 Windows

管理员[启用桌面工具](helm.zh-CN.md#desktop-tools)后，打开自己的 Windows 桌面并接管操作。把文件拖到桌面画面上，或点 **上传文件** 多选。上传文件夹前请先压缩。独立窗口需要保留原控制台的登录。离线桌面也能上传。

文件放在 Windows 公共桌面 `C:\Users\Public\Desktop`，同一台虚拟机里的其他 Windows 账号也能看到。平台保留原文件名，先在临时目录回读校验，再送到桌面。遇到同名文件会停止并保留原文件。文件服务未就绪时，请等待 Windows 启动并确认 QEMU Guest Agent 已启用文件操作和进程控制。平台仅提供固定的收发和目录操作。

### 在当前实例内回到某一时刻

在运行中的临时桌面点 **原生快照 → 创建快照**，可先填写名称。快照包含磁盘、运行内存和设备状态。等待完成提示后再继续操作。可在列表选择 **恢复** 或 **删除**，二次确认后执行。连接中断时重新打开同一实例，刷新列表核实结果。

**恢复会覆盖该时刻以后的改动。** 画面可能短暂停顿，外部网络连接可能需要重连。账号权限、联网策略、到期时间和外部系统不会回退。快照只在本次实例中有效，停止并删除、到期回收后一起清除。需要跨实例保留时，创建沙箱时请选择保留工作盘。

### 使用和恢复个人快照

打开 **环境库 → 使用模板**。只需临时使用时保留默认设置。需要跨会话保存时，在 **停止时** 选择 **保留工作盘 · 可打快照**。复制完成后到 **沙箱** 点 **启动**。已经启动的临时桌面不能事后转成工作盘。

关机并等待状态变为已停止，点 **打快照**。管理员也可在 **更多 → 创建个人快照** 操作。进入 **沙箱 → 我的 Windows 快照** 或 **项目归档**，选 **恢复为新桌面** 并填写新名称。旧桌面仍然保留。磁盘快照只保存写到磁盘上的内容，未保存的内存和运行中的程序不会恢复。

工作盘、版本和快照会额外占用存储。创建前可查看剩余盘数，系统会扣除空间预留和已有占用，再核对账号与镜像版本的上限。复制名额用完时自动排队。在 **任务中心** 可查看处理节点、最近核对时间和失败原因。排除故障后在原任务上点 **继续任务** 或 **重试任务**。磁盘身份或运行代次变化后需要重新确认来源。删除工作盘不会连带删除个人快照。清理闲置版本时，先撤销成员权限并停用，清理关联工作盘和个人快照后，才可点 **删除已停用版本**。此操作不可撤销。没有看到工作盘选项时，请检查账号权限以及 [Helm 离线系统盘复制设置](helm.zh-CN.md#offline-system-disks)。

### 多人同时使用同一份系统盘

同一系统盘只需导入一次。多人分别选择已发布的模板和临时模式，KubeVirt 用同一个只读基础卷启动虚拟机，每台虚拟机把自己的修改写入独立的写时复制层。一个人的修改不会改变模板或另一台虚拟机。实例回收后，这一层随之删除。只把需要保留的文件放进项目目录，受管模式可单独保存项目内容。公开模板的整机保留需要可克隆卷。受限 Windows 模板也可通过离线复制准备独立工作盘。

镜像页显示的是虚拟容量和当前写入层数量。虚拟容量为 40 GiB 的模板同时开三台，不会在启动时先复制三块 40 GiB 系统盘。实际占用包括基础卷、各实例的写入量和运行时开销。启用本地磁盘余量保护后，新分配会为各实例可能增长到的容量预留预算，并计入待导入镜像和系统保留空间。这个预算不写入磁盘。基础卷为单节点读写时，多台实例仍需调度到可挂载该卷的同一节点。

### 导入、验证和发布

1. 管理员打开 **平台镜像 → 导入系统盘**，选择文件和操作系统。初次验证普通系统建议选 **仅桌面**。只有在 Windows 客体中配置了配套服务，才选 **终端和桌面**。
2. 点击 **上传并验证** 后才会发送磁盘数据。每块 8 MiB。中途退出后，在平台镜像中选 **继续上传**，重新选原文件。已确认部分会逐块比对。完整摘要校验、CDI 导入和试启动在服务端继续。
3. 查看验证结果。仅桌面检查显示协议握手，不能证明系统已经登录。受管模式还要确认客体 Agent 的协议响应。两种模式均要求核实 KVM 设备、虚拟机归属和试启动资源回收。失败时可核对原因并重试，或取消未发布的导入。
4. 只需定向发布时，按上面的管理员配置流程操作。若确实允许所有有创建权限的成员使用，才选择 **向全部成员发布**。每次导入有独立版本 ID。同名的不同版本用摘要区分。**停用** 阻止新分配并保留原盘，原系统可按需重新发布。
5. 从 **环境库 → 使用模板** 或 **沙箱 → 新建沙箱** 选择版本、整核 CPU、内存和使用期限。仅桌面模式提供显示和输入，可选配文件上传和原生快照。受管 Windows 可以关闭桌面，仍能使用 PowerShell、项目文件、任务和制品。

| 保存方式 | 释放后的结果 |
| --- | --- |
| 删除临时数据 | 系统盘写入随实例释放。先导出需要的结果。 |
| 保留项目文件 | 受管 Windows 将工作目录中的 project 子目录按版本归档。执行“保存并停止”后再次启动，可在新实例恢复。单个压缩版本最多 256 MiB。 |
| 保留整机磁盘 | 公开模板需要已验证可克隆的 CSI 存储。为项目保留独立系统盘，停止后仍占存储，永久删除项目时才清理。不能领取预热实例。 |

上述模式都不保存运行内存。先保存打开的文件。重启请求受理后，请再次确认系统和应用已就绪。预热池仅匹配相同版本、运行时和资源规格，领取后沿用剩余有效期。网络默认离线。受管 Windows 中，允许联网的命令通过现有受控代理访问服务，图形应用不自动获得网络。

### 怎么判断系统能用了

沙箱列表和详情会分别显示下面三种状态。接入 API 时，查看绑定结果里的 `vm_status`，先核对本次运行的 `sandbox_id` 和代数。

| 状态 | 可以做什么 |
| --- | --- |
| 虚拟机运行中 | 系统已确认虚拟机和对应的启动 Pod 使用了 KVM 设备。这时 Windows 可能还在开机。 |
| 显示已验证 | 已收到显示服务的正确响应。打开桌面可查看启动进度，浏览器连接状态单独显示。 |
| 系统就绪 | GoldenHoop 客体服务已响应，可以提交命令。仅收到 QEMU 客体代理信号时显示“系统服务已响应”，不会开放命令权限。没有信号时显示“系统未确认”。 |

字段依次为 `machine`、`display` 和 `guest`。自动执行任务前请等待 `guest` 返回 `agent_ready`，并单独检查目标程序。重启后旧状态会失效。`observed_at` 记录最近的检查时间，90 秒没有新数据时不再沿用就绪状态。登录结果请在桌面里确认。

### 管理员启用 QEMU

统一控制面使用同一个 Kubernetes Worker。准备 x86-64 KVM 节点、[KubeVirt](https://kubevirt.io/user-guide/cluster_admin/installation/)、[CDI](https://kubevirt.io/user-guide/storage/containerized_data_importer/) 和支持 Filesystem 的存储类。禁用软件模拟，核实实际节点有可分配的 KVM 设备。单节点本地卷可能限制调度位置。先验证存储类的克隆支持，再启用整机保留。安装这些集群级组件需单独评审。

```bash
goldenhoop qemu plan --installation "$INSTALLATION_ID" --namespace goldenhoop-qemu
```

这条命令只打印专用命名空间、服务账号和 RBAC 清单。核实命名空间未被占用后，再由集群管理员应用清单。为该账号提供可轮换的令牌文件，不使用集群管理员凭据。为 API 和 Worker 建立同一私有可写目录，权限 0700。将以下示例中的占位值改为实际值，将配置文件的绝对路径写入统一服务配置的 `qemuConfig` 字段。通过原安装向导重新审阅并应用服务计划。

```json
{
  "installation": "<安装 ID>",
  "namespace": "goldenhoop-qemu",
  "namespace_uid": "<该命名空间的 UID>",
  "root": "/var/lib/goldenhoop/qemu",
  "api_server": "https://<集群 API 地址>",
  "ca": "/etc/goldenhoop/qemu/api-ca.pem",
  "token_file": "/etc/goldenhoop/qemu/token",
  "storage_class": "<存储类名称>",
  "upload_proxy": "https://<CDI 上传服务域名>",
  "upload_ca": "/etc/goldenhoop/qemu/upload-ca.pem",
  "windows_optimizations": "auto",
  "local_free_reserve_gib": 16,
  "clone_storage": false
}
```

配置文件和令牌权限为 0600。控制服务在集群外运行时，可用可选的 `upload_address` 指定 CDI 服务的可达 IP，TLS 仍核对域名。分片默认保存在私有目录。可选的 `object_storage` 指向私有 JSON 文件，包含 endpoint、bucket、region、access_key_file 和 secret_key_file。这里只配置密钥文件的路径。临时分片与普通制品使用不同前缀。不配置 QEMU 时其他运行时照常工作。

示例适用于上传分片、转换临时文件和系统盘共用同一文件系统的部署。省略 `max_upload_gib`、`max_disk_gib`、`max_staging_gib` 即可按可用空间自动判断。已有部署需在 **API 和 Worker 两端** 同步移除这三项配置。管理员明确设置的上限仍会生效。若同时配置了虚拟磁盘和暂存总量上限，单文件上限默认取二者中较小值。独立存储请省略本机预留项，并显式配置虚拟磁盘和暂存上限，镜像目录所在磁盘无法反映独立存储的余量。

控制台先读文件头的前 512 字节，估算上传文件、转换临时副本和按 GiB 向上取整的虚拟盘占用。例如，导入 14 GiB 的文件，虚拟盘容量为 80 GiB，扣除预留后至少还需 108 GiB。服务器会再次核对，并扣除暂停的上传、其他未完成任务与写入层的预留。存储类与卷配额仍有效。镜像列表通过 `configured_limits` 返回管理员设置，`local_budget_bytes` 返回实测共享余量，`max_bytes` 和 `max_disk_bytes` 返回协议允许的上界。

**镜像版本**　导入 `desktop_v4.0.1.qcow2` 时，页面会建议填写 `v4.0.1`，提交前可修改。命令行 `goldenhoop qemu import` 可加 `--image-version v4.0.1`，续传时保持一致。旧镜像在「平台镜像」核对完整 SHA-256 后可补录一次，也可用 `goldenhoop qemu label-version <UUID> --sha256 <摘要> --image-version v4.0.1`。补录不会更换磁盘或扩大授权。配置草稿另存时独立填写新版本号。程序选盘仍使用不可变的 `version_id`，`image_version` 只作显示。

平台镜像会显示 Windows 加速是否就绪。检查通过时，镜像列表接口的 `windows_profile` 会返回 `optimized`、`standard` 或 `unavailable`。`windows_optimizations` 默认使用 `auto`。当同一台就绪的 KVM 节点具备全部必需能力时，系统会启用 [Windows 虚拟时钟和中断优化](https://kubevirt.io/user-guide/user_workloads/guest_operating_system_information/)，并限定调度到兼容节点。选择 `required` 时，缺少能力会阻止 Windows 启动。选择 `off` 会使用普通硬件配置。此项只影响新建的 Windows 虚拟机。

### 配置 Windows 客体

在 Windows 上从同一份代码运行 `cargo build --release --locked -p goldenhoop-agent`。仅在专门制作的隔离客体中，将该可执行文件注册为名为 `GoldenHoopGuest` 的 Windows 服务，启动参数为 `windows-service`。使用普通服务账号，授权它使用 COM1 和独立的工作目录，默认目录为 `C:\Workspace`。只在这个服务的环境中设置 `GOLDENHOOP_ISOLATED_AGENT=1`。可用 `GOLDENHOOP_GUEST_WORKSPACE` 指定已有的本机磁盘路径。不要在宿主机上启用该服务，也不要在客体内放置控制面凭据。

控制面与客体通过受限串口通信，文件工具接收项目相对路径。使用 `environment_list` 或 `sandbox_catalog` 读取真实版本。全局授权可用 `sandbox_allocate` 申请，配对密钥仅允许其原项目。权限中单独勾选重启和停止，才可在配对会话中提交相应操作。已有授权不会自动增加权限。

## Windows 桌面与离线归档

有 KubeVirt 的管理员可以在独立命名空间准备已授权、可从 SATA 启动的 Windows 系统盘，使用已绑定的 Filesystem PVC。运行 `goldenhoop windows --help`。以下命令只输出清单。

```bash
goldenhoop windows --context "$CONTEXT" --namespace "$NAMESPACE" manifest --id "$VM_ID" --pvc "$WINDOWS_PVC" --uefi
```

`VM_ID` 是本次分配的唯一 UUID。将 `manifest` 换成 `start` 才会提交。保留返回的 Kubernetes UID，用相同上下文和命名空间执行 `status "$VM_ID"`、`connect "$VM_ID" --uid "$UID_FROM_KUBERNETES"` 或 `stop "$VM_ID" --uid "$UID_FROM_KUBERNETES"`。请先在 Windows 内保存数据。该模式使用 [KubeVirt 临时写时复制磁盘](https://kubevirt.io/user-guide/storage/disks_and_volumes/#ephemeral)，关闭后丢弃更改，默认不挂 Pod 网卡。连接使用本机 virtctl。VMI 进入 Running 仍需在查看器内确认 Windows 就绪。此路径不提供 Linux 沙箱 API 或 Firecracker 休眠。

对已停止写入的镜像或快照文件，可在受保护的私有目录执行 `goldenhoop backup archive --store "$COLD" pack "$SOURCE"`。保留返回的归档 ID。后续归档复用相同的 4 MiB 压缩块。用 `restore "$ARCHIVE_ID" "$NEW_PATH"` 恢复到新文件，或用 `extract "$ARCHIVE_ID" "$NEW_PATH" --offset 0 --length 4096` 按需读取一段。归档须与运行中目录隔离，需单独加密和备份。恢复文件不会移交运行实例的所有权。内存快照仍遵循[单次恢复规则](public-snapshot-restoration.zh-CN.md)。

<a name="scheduled-images"></a>

## Kubernetes 开发镜像

管理员需要准备 Linux amd64 的 OCI 归档。每个镜像须包含对应的开发工具，并将同版已验证的静态 Agent 放到 `/usr/local/bin/goldenhoop-agent`。批准前应核对完整镜像及其来源。普通 Docker 开发镜像归档不能直接替代该归档。

`environments.json` 使用 JSON 对象，把需要的名称（`python`、`nodejs`、`rust`、`browser`、`office`、`ai-coding`、`data-analysis`、`vscode`）映射为完整仓库名、`@sha256:` 和清单摘要组成的固定引用。归档内 `index.json` 中每个描述符的 `io.containerd.image.name` 都应与登记的固定引用一致，不得包含未登记镜像。向导核对 CRI 身份和镜像配置摘要。节点缺少已批准镜像时，该环境不能启动。

要构建带桌面的开发镜像，使用源码中的 `scripts/build_supervised_catalog.py`。在隔离的 Linux 构建主机上提供已校验、固定摘要的源镜像清单、同版静态 Agent、containerd 客户端和已校验的只读桌面根文件系统。向导从同一目录读取 `environments.tar`、`environments.json` 和 `desktop-environments.json`。第三个文件只列出已验证可提供图形会话的环境。不要手工给普通命令镜像添加此标记。

<a name="pair-agent"></a>

## 首次配对和继续开发

1. 在统一控制台创建 Python 等开发沙箱，选择 **保留项目文件和依赖缓存**。管理员在沙箱中点击 **连接 Agent**，选择角色、有效期和允许的操作。
2. 点击 **生成配对提示**。选择操作系统与客户端，把 **复制配对提示** 的内容交给 Agent。安装器校验 CLI 和 Skill 文件，注册 MCP。Windows 使用当前用户的凭据管理器。Linux 需要已解锁的 Secret Service 和 `secret-tool`。无需把长期凭据放进对话或配置文件。
3. 在 10 分钟内核对客户端返回的 12 位确认码。只有两边相同且权限正确时才点 **确认配对**。由客户端执行 `goldenhoop agent confirm --profile <名称>` 完成确认。若命令不在 PATH，使用安装回执里的 cli 完整路径。重载 MCP 或新开会话。
4. 让助手开始远程开发。配对的 MCP 使用 `sandbox_connect` 确认目标，使用 `files_list`、`files_read_batch` 和 `files_write_batch` 读写文件，使用 `sandbox_exec` 运行测试。批量写入逐项核验。存在差异的文件必须先读取当前摘要。部分写入失败时只核对未确认的文件。
5. 获得自动保存授权后，成功且已回收的同步命令会尝试保存新版本。保存失败时先核对版本，避免重复执行命令。手动保存用 `workspace_save`，同时传入读取到的 expected_version 和本次唯一 key。异步执行可用 `execution_start` 和 `execution_events` 续读，结束后单独保存。

| 选择 | 效果 |
| --- | --- |
| 查看者 | 可以查看本项目的文件和状态。 |
| 开发者 | 可以编辑和执行，保存、自动保存和跟随项目唤醒分别授权。 |
| 维护者 | 可额外授予项目白名单修改或已停止项目的删除权限。 |
| 次数上限 | 按不同请求键统计命令或终端启动次数，0 表示不限。终端内的指令不单独计费。启用上限时不接受定时任务。 |

在 **Agent 接入** 核对最近通信、到期时间和剩余次数。轮换完成后，旧密钥失效，原项目、有效期和剩余预算保留。多个 Agent 可分别授权。使用同一个项目时共享文件，建议将独立任务分到不同目录。若需要文件隔离，请改用不同的沙箱。共享联网沙箱的执行者可以使用该项目已经授权的联网和服务代理。

```bash
goldenhoop agent profiles
goldenhoop agent doctor
goldenhoop agent connect
goldenhoop agent exec -- python3 -m unittest
goldenhoop agent sync ./project
goldenhoop agent sync ./project --apply
goldenhoop agent sync ./project --pull
```

`agent use <名称>` 切换后续会话默认项目。同步默认预览，核对后再加 `--apply`。只传输需要覆盖的内容，遇到冲突先停止，双方缺少的文件都不会自动删除。常见凭据、构建产物和依赖目录会跳过，仍要自行检查上传范围。文件夹导入和 Agent 同步最多处理 4096 个文件，每个文件最大 16 MiB，合计最多 256 MiB。Agent 遍历时还会把子目录计入 16384 个路径的保护上限。加入依赖和缓存后，保存版本前仍要检查压缩包大小和剩余空间。

需要限制本地执行时，用 `goldenhoop agent launch codex -- "在远端运行项目测试"` 启动单独的只读客户端会话，禁用内置命令执行工具并只提供配对 MCP 的配置。可选用 `claude-code`，用 `--dry-run` 预览参数。常规客户端的全局权限不会改变。外部编排器还可以启动 `goldenhoop agent remote-only`，从标准输入逐行提交 JSON，如 `{"tool":"sandbox_connect","arguments":{}}`。该接口仅分派允许的远端工具，未知工具立即失败。若客户端还有额外插件或钩子，需从宿主策略限制它们。

### 发布官方命令行客户端下载

管理员可通过控制台的 HTTPS 地址提供同版客户端。从核准的代码版本分别为各平台构建 `goldenhoop-cli`，计算每个可执行文件的 SHA-256。将程序放到统一控制面配置文件所在的目录，文件名中使用完整的小写摘要。

| `agent_clients` 中的平台名 | 文件名 |
| --- | --- |
| `windows-x86_64` | `goldenhoop-windows-x86_64-<sha256>.exe` |
| `windows-guest-x86_64` | `goldenhoop-windows-guest-x86_64-<sha256>.exe`（可选，由 `goldenhoop-agent` 构建的 Windows 客体服务） |
| `linux-x86_64` | `goldenhoop-linux-x86_64-<sha256>` |

在配置文件中添加 `agent_clients` 对象，键为已发布的平台名，值为对应的完整摘要。在维护窗口重启控制服务后，检查 `/console/clients/manifest.json`，确认各平台下载结果与原始摘要一致。下载文件对外公开，请勿包含密钥或私人配置。未发布的平台需要提前在客户端安装已核验的同版程序。

<a name="skill-updates"></a>

## 让 Agent 定期检查 Skill

配对客户端共用 `goldenhoop agent check`。立即检查加 `--force`，持续检查加 `--watch`，已有计划任务时只运行单次检查。确认更新后执行 `goldenhoop agent update` 并重载客户端。CLI 和 MCP 使用同一个程序。检查不会提交 API 密钥。

手动安装的 Skill 可在 **Agent 接入** 选择频率。首次使用复制安装提示，已有安装复制检查提示。地址跟随当前服务入口。旧版没有 `scripts/updates.py` 时先核对并更新完整技能包。客户端设置 `GOLDENHOOP_ENDPOINT`，在技能目录运行以下任一命令。

```bash
python -B scripts/updates.py
python -B scripts/updates.py --force
python -B scripts/updates.py --watch --interval-hours 12
```

默认每 24 小时查询一次公开清单。没有常驻进程时，在下次使用时补查。第三条命令会保持前台运行，按 Ctrl+C 停止。清单不完整或连接中断时，保留上次成功检查时间，常驻模式 5 分钟后重试。可用 `GOLDENHOOP_SKILL_CHECK_HOURS` 设置 1 至 720 小时。检查不发送 API 密钥，会核对摘要和本地差异，只提醒，不覆盖本地修改。返回 0 表示一致，10 表示有差异，1 表示未能核实。手动安装更新前核对同源清单、归档和各文件的 SHA-256。

## 接入 MCP

在安装向导的 **管理中心 → 配置 Agent 工具** 里，可以生成配置、测试连接、给指定沙箱发放 24 小时有效的密钥，或查看当前用户的 MCP 客户端。首次安装时也可以走 **自定义安装 → Agent 工具**。

向导使用 Kubernetes 安装包里的 `bin/goldenhoop`。它是静态链接的，Ubuntu 22.04 也可以单独使用。从 beta.5 起，原生单机服务包需要 glibc 2.35 或更高版本。beta.4 需要 glibc 2.38。

在运行 AI 助手的电脑上安装与服务器版本一致的 `goldenhoop`。在设置了服务地址和令牌的终端执行以下命令，启动助手时也要让它能读取这两个环境变量。

```bash
goldenhoop mcp --config
goldenhoop mcp --check
goldenhoop mcp --clients
```

将第一条命令输出的配置导入助手。第二条命令应列出工具。每个客户端通过标准输入输出和一个 `goldenhoop mcp` 进程通信。第三条命令只列出本机当前用户登记的连接。用 sudo 启动向导时，看到的是 root 的连接。密钥只允许访问一个已有沙箱时，助手可以在该沙箱内执行获准的操作。要创建新沙箱，需要整个实例的相应权限。

先让助手调用 `profiles` 查看可用环境，再按需调用 `sandbox_create`、`sandbox_exec`、`file_write`、`file_read` 和 `sandbox_destroy`。每次新操作分配独立的 `key`，没有收到结果时，用相同的参数和请求键重试。桌面工具使用固定的 `workspace_id`。

## 准备环境模板

在运行 Docker 的 Linux 服务器上，选 **配置 Agent 工具 → 在线构建官方环境模板**，或执行下面的命令。前两条会列出模板、构建并检查 Python 环境。第三条把镜像导出到 `python.tar`，供另一台服务器离线导入。使用模板前，确认该服务器的 `local-gvisor` 可用，且镜像已在本地。

```bash
goldenhoop catalog list
goldenhoop catalog build python
goldenhoop catalog export python python.tar
```

可选模板有 `python`、`nodejs`、`rust`、`browser`、`office`、`ai-coding`、`data-analysis` 和 `vscode`。浏览器模板可在 Playwright 启动参数中指定 `executable_path="/usr/bin/chromium"`。可休眠的 `desktop` 由向导的 **可休眠桌面** 单独部署。

在离线主机上选 **配置 Agent 工具 → 导入离线模板归档**，用可信渠道取得导出时打印的归档 SHA-256 和完整镜像 ID。也可以运行 `goldenhoop catalog import python python.tar "$ARCHIVE_SHA256" "$IMAGE_ID"`。使用 `goldenhoop catalog build python --context ./custom` 从自有 Dockerfile 构建，会更新本机同名标签。需要固定内容时用构建输出的镜像 ID。

在控制台 **环境库** 选择环境，或在应用中用 Python 的 `CreateSandbox.from_template("python")`、Rust 的 `goldenhoop_client::environment("python")?`、TypeScript 的 `environment("python")` 创建请求。

## 桌面联网和浏览器

桌面默认离线。在桌面服务器上打开 **配置 Agent 工具 → 调整桌面联网授权**，输入活动工作区 ID，选择完全离线、指定域名、指定内网服务或代理。每个目标填写一个精确的 `域名=IPv4:端口`，私网模式只接受 RFC 1918 地址。代理使用 CONNECT，HTTPS 代理还需要证书域名。授权会替换该工作区原有目标，恢复桌面后需要重新授权。

例如，先让桌面处于运行状态。在服务器上把 `WORKSPACE` 设为它的工作区 ID，把下方域名、地址和端口换成你获准访问的服务。

```bash
sudo goldenhoop-desktop network "$WORKSPACE" --allow "reports.internal=10.20.0.5:443" --private
```

后台服务（worker）每秒重新读取授权文件，日志中的 `desktop_egress` 记录目标和连接结果。Chromium、Firefox 使用虚机内的 SOCKS5 代理，其他应用需显式配置 `socks5h://127.0.0.1:1080`。宿主机按名称匹配后连接固定 IP 和端口。该授权允许 TCP 字节流，同 IP 的站点和 URL 路径需要由上游代理进一步约束。

在运行脚本的电脑上设置 `GOLDENHOOP_ENDPOINT`、`GOLDENHOOP_API_TOKEN` 和 `WORKSPACE`，使用相同的工作区 ID。把示例网址和页面元素换成你刚授权的站点。

```python
import os
from goldenhoop import Desktop

with Desktop.connect(os.environ["WORKSPACE"]) as desktop:
    browser = desktop.browser()
    browser.goto("https://reports.internal/")
    browser.fill("#query", "sales")
    browser.click("#search")
    print(browser.text("#result"))
    browser.screenshot("report.png")
```

看到查询结果并确认 `report.png` 已保存后，在服务器上运行下面的命令，关闭桌面联网。

```bash
sudo goldenhoop-desktop network "$WORKSPACE" --offline
```

Rust 的 `desktop.browser()` 和 TypeScript 的 `desktop.browser()` 提供相同的异步操作。选择器必须唯一。通过 `snapshot()` 获取页面摘要。CDP 只在虚机内通信。

<a name="预览回放和分叉"></a>
<a name="preview"></a>

## 在自己的电脑上预览沙箱里的网页

在本机容器或支持预览的 Kubernetes gVisor、Kata 沙箱里启动 HTTP 服务。可以直接在「服务预览」里打开只读首页或复制最长十分钟的临时链接。链接仅加载根路径的 UTF-8 文本或 HTML，上限 2 MiB，禁用页面脚本与外部资源。不要公开链接，用完后撤销。要操作网页，点击 **更多 → 服务预览 → 打开应用**。浏览器会在独立地址加载脚本和样式，支持表单、应用会话和 WebSocket。点击 **关闭预览** 可以断开连接，应用继续运行。一次性入口请勿外发。HTTPS 网关会在同一 IP 上临时分配一个端口，沿用控制台的访问白名单。直接调用回环 API 时，浏览器须位于 API 主机。网络只开放控制台端口时，可用下面的本地命令。打开控制台的 **更多 → 服务预览**，或在自己的电脑上运行 `goldenhoop preview "$SANDBOX"`。将 `SANDBOX` 设为对应的沙箱 ID，命令会列出沙箱用户正在监听的端口。

假设服务在 5173 端口运行，执行 `goldenhoop preview "$SANDBOX" --port 5173 --seconds 600`。在同一台电脑上，用 Edge 或 Chrome 打开命令返回的临时地址。预览支持 HTTP 和 WebSocket。按 Ctrl+C 可提前结束。沙箱终止、权限失效或链接到期时，预览也会结束。

要录下操作过程，请看[桌面录像和回放](desktop.zh-CN.md#replay)。控制台的「任务时间轴」可以回放已保存的命令输出，汇总最近 128 条文件接口写入、删除、桌面休眠和人工接管等操作。它不会监控程序内部的文件系统调用。完整审计记录需要管理员权限。

<a name="fork"></a>

## 从一份快照启动多组试验

把 `SNAPSHOT` 设为[已就绪的根磁盘快照](public-snapshot-api.zh-CN.md) ID，执行 `goldenhoop fork "$SNAPSHOT" --count 3 --key experiment-17`。这会启动三个独立沙箱，每个有效期 600 秒。为每组新试验换一个请求键。同一组中途断线时，沿用原来的键重试。

逐个检查返回的沙箱 ID 和错误信息。试验完成后，用 `goldenhoop delete ID` 逐个释放沙箱。Python、Rust 和 TypeScript 都可以用 `client.fork(snapshot, target, key)` 每次启动一个副本。要保留正在运行的进程，请改用[支持创建独立副本的内存快照](public-snapshot-restoration.zh-CN.md)。

## TypeScript

在运行应用的电脑上准备 Node.js 22 或更高版本。使用[对应版本的 SDK 安装包](download.zh-CN.md#assets)。如果你用的是源码，在 `sdk/typescript` 目录依次运行 `npm ci`、`npm test` 和 `npm pack`。进入你的应用目录，用 `npm install /path/to/client.tgz` 安装，把路径换成实际文件名。

按[接入指南](clients.zh-CN.md)设置 `GOLDENHOOP_ENDPOINT`、`GOLDENHOOP_API_TOKEN`、`GOLDENHOOP_PROFILE` 和 `GOLDENHOOP_IMAGE`。选一个带 `/bin/cat` 的镜像。把下面的代码保存为 `hello.mjs`。这段 TypeScript 示例只用了标准 JavaScript 语法，可以直接运行 `node hello.mjs`。

```typescript
import { strict as assert } from "node:assert";
import { randomUUID } from "node:crypto";
import { Client } from "@goldenhoop/client";

const { GOLDENHOOP_ENDPOINT: endpoint, GOLDENHOOP_API_TOKEN: token,
  GOLDENHOOP_PROFILE: profile, GOLDENHOOP_IMAGE: image } = process.env;
assert.ok(endpoint && token && profile && image, "Check the four GoldenHoop variables");
const client = new Client(endpoint, token);
const box = await client.create({ profile, image, ttl_seconds: 300 }, randomUUID());
try {
  const message = Buffer.from("Hello from GoldenHoop\n");
  await client.writeFile(box.id, "hello.txt", message);
  const result = await client.run(box.id, { argv: ["/bin/cat", "/workspace/hello.txt"] });
  assert.equal(result.execution.state, "succeeded");
  assert.deepEqual(result.stdout, message);
  assert.deepEqual(await client.readFile(box.id, "hello.txt"), message);
  process.stdout.write(result.stdout);
} finally {
  const final = await client.terminate(box.id, randomUUID());
  assert.equal(final.state, "terminated");
  assert.equal(final.cleanup, "complete");
  console.log("Sandbox cleanup: complete");
}
```

正常情况下会依次看到 `Hello from GoldenHoop` 和 `Sandbox cleanup: complete`。如果执行中断，先根据保存的 ID 查找记录。

## 断线后继续观察命令

每次提交前保存请求键（幂等键）。没有收到结果时，用相同的参数和键重试。Python 的
`UncertainRequest.idempotency_key`、Rust 的 `Error::UncertainRequest(key)` 和
TypeScript 的 `UncertainRequest.idempotencyKey` 都能取回原键。

服务已受理命令后，保存执行 ID。连接中断时，SDK 会从最后确认的序号读取后续事件。
如果仍然失败，用异常中的执行 ID 重新读取完整输出。等待超时仅结束本次等待。
要停止服务器上的命令，请调用 `cancel`，再检查命令是否已经结束、`cleanup` 是否显示 `complete`。

| SDK | 恢复观察 | 等待超时 |
| --- | --- | --- |
| Python 同步或异步 | `client.observe(sandbox_id, execution_id, timeout=60)` | `WaitTimeout.identity` |
| Rust | `client.observe(sandbox_id, execution_id, Duration::from_secs(60), 4 * 1024 * 1024).await` | `Error::Timeout(id)` |
| TypeScript | `await client.observe(sandboxId, executionId, 60000)` | `WaitTimeout.identity` |

桌面的空闲时间和自动休眠设置见[休眠与恢复](desktop.zh-CN.md#resume)。更多调用方式见[接口索引](api-reference.zh-CN.md)。

## 批量评测

创建一个 `task.yaml`。每个模型、提示词和重复次数都会分配独立环境。

```yaml
name: total
task: 计算 6 × 7 并把纯数字写入 total.txt
template: python
timeout: 120
variants:
  - {model: baseline, prompt: 请检查结果}
  - {model: candidate, prompt: 直接计算}
verify:
  file_exists: total.txt
  expected_total: 42
```

```bash
goldenhoop eval task.yaml --agent ./adapter --repeat 2 --output results
```

`--agent` 可以重复指定，指向可信的客户端可执行文件。它从标准输入读取首行 JSON，包含任务、模型、提示词、ID 和工具清单。每次写一行工具请求并刷新，读取一行回复。例子中的参考解可发送 `{"name":"file_write","arguments":{"path":"total.txt","text":"42"}}`，收到成功回复后发送 `{"done":true}` 并以 0 退出。适配器自行连接模型。每次最多 512 次调用。

最终校验支持 `text_equals`、`sha256` 和 `expected_total`。对于 XLSX，验证首张表的缓存数值，可用 `cell: B12` 指定单元格，默认读取最后一个数值单元格。每次运行保存结果文件、轨迹与回收状态。用控制台“Agent 评测”打开 `results/report.json`，核对通过率、耗时、工具调用数和失败原因。

## 集群容量

管理员打开 **系统管理 → 集群与节点**，可分别查看常规沙箱和可休眠桌面沙箱的预计可创建数量。两项估算共用配额，不能相加。给 Python 等开发环境开启图形桌面仍计入常规沙箱。预热实例和未完成回收的实例持续占用配额。

例如，共享配额还可容纳 6 个常规沙箱，节点只剩 2 个可休眠桌面名额。此时只创建可休眠桌面，最多可创建 2 个，能否启动还要看节点资源和调度结果。若显示「暂无估算」，先核对节点和桌面执行服务是否就绪。系统只采用当前安装已登记的执行服务上报的容量，并核对节点标识、启动记录和资源池。

多套独立服务之间可以用[多机网关](fleet.zh-CN.md)分配新任务。下面的操作在同一 Kubernetes 集群内进行。

```bash
goldenhoop capacity --context production --selector pool=agents
```

需要 kubectl、读取节点、跨命名空间列出 Pod 和读取 Metrics API 的权限。默认采样一次，按 1 CPU 和 1 GiB 估算空闲槽位，可用 `--cpu-millis` 和 `--memory-mib` 调整。逐项比较实测用量和 Pod 资源请求，按较大值扣减，计入初始化容器、常驻边车和 Pod 开销。封锁、未就绪、资源承压或带有禁止调度污点的节点计为零。

确认节点范围后，具备节点修改权限的管理员可定期写入调度偏好。

```bash
goldenhoop capacity --context production --selector pool=agents --apply \
  --watch-seconds 30 --reserve-cpu-millis 500 --reserve-memory-mib 512
```

以上命令每 30 秒刷新一次，每个节点预留 500 毫核和 512 MiB。刷新周期可选 15 至 90 秒。发布进程停止后，新建 Pod 和控制台会自动忽略超过两分钟的样本。已有 Pod 保留创建时的偏好。

还可添加以下选项。先去掉 `--apply` 查看估算，再决定是否写入节点标签。

- `--ephemeral-mib 512` 按每个任务需要 512 MiB 临时存储估算。会扣除已有 Pod 请求的空间，实际剩余磁盘容量还要结合节点监控检查。
- `--image-cache` 从节点报告的镜像中选取最多 32 个固定摘要。调度新 Pod 时优先选择缓存了所需镜像且有余量的节点。
- `--numa` 需要集群提供 NodeResourceTopology 和读取权限。用最近两分钟的同一 NUMA 区域内可用 CPU 与内存判断任务能否放在一起，缺少可信时间戳时跳过这项偏好。

这些偏好只影响候选顺序。节点范围、资源申请、隔离配置、镜像摘要和实际运行前检查仍由 Kubernetes 和运行环境执行。调度器继续执行原有的资源和放置约束，维护前仍应使用 cordon 封锁节点。

创建预热池时可选择五分钟预测，取最近一分钟领取数与五分钟每分钟均值向上取整后的较大值，受池上限约束。运行概览从最多 512 个成功操作样本统计创建与快照恢复耗时。
