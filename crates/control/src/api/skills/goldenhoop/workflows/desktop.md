# 云电脑

优先用 desktop_list 与 desktop_state 确认用户所指的工作区、sandbox_id、generation、phase。指定的新任务可领取就绪桌面或创建新桌面。启动应用用 desktop_launch，然后 desktop_screenshot 观察结果。操作前确认窗口与任务匹配，每次操作后验证。用户要求休眠再用 desktop_hibernate。恢复后重新查询绑定，对照原工作区和新代次。不要把查看器票据放在公开输出。
