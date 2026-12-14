# 沙箱和终端

按用户指定环境和目标选用。未知时先取 capabilities。明确指定已有沙箱时用 sandbox_get，先确认未过期。新建使用已登记环境名。命令用 argv 数组，工作目录和环境变量需要保留时开一个 session_open，保存 session_id 和最后事件序号，重连用 session_get、session_read。关闭前确认已取回结果。一次性命令使用 sandbox_exec。
