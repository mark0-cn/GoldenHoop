# 批处理、预热与存储

使用前查询配额和授权。使用 environment_batch 按已登记的环境名申请 1 至 16 个成员。需要明确模板时用 batch_create 并传入 CreateSandboxBatch。使用 environment_pool 创建 1 至 8 个预热名额。仅当用户需要长期占用资源时创建池，任务结束后按约定用 pool_retire 停用自建池。分别跟踪每个成员的操作、命令与回收状态。重试只处理尚未确认的工作。领取预热实例时同一幂等键对应同一资源，领取后仍沿用原到期时间。桌面池使用 desktop_claim。持久数据挂载前核实卷属于同一运行环境。卷和制品有独立生命周期，清理临时沙箱时不要顺手删除它们。

使用 `goldenhoop workspace import <sandbox> <本地仓库>` 前先检查仓库可信且用户允许传输已提交内容。只导入 HEAD 的文件树。用 `goldenhoop workspace diff <sandbox> <新补丁路径>` 导出受版本控制的改动，不自动提交、上传或合并。用户明确授权后，可用 workspace review-patch 先核对基础提交和补丁，只有确认了目标仓库、改动及对应摘要才可使用 --publish 和 --approved-sha256 建立草稿 PR。用户提供的工作树或仓库可能含敏感文件，导入前须核对范围。

可信适配器运行 `goldenhoop eval task.yaml --agent ./adapter --parallel 2 --repeat 2 --output results`，按需添加 --scheduled 使用服务端登记环境。结果在 report.json，训练摘要在 training.jsonl。reward 为 1 表示验收且回收都成功。不得推断失败任务的具体失败阶段，须参考该次 trace.json。
