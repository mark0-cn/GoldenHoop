# Use a resumable desktop in your browser

[简体中文](desktop.zh-CN.md) · [Handbook](README.md)

The desktop runs on a Linux server. From Windows, you can edit a document, run programs, hibernate the desktop and return to the same windows later.

**Already have the desktop URL and a token?** [Connect now](#windows). To host it yourself, [start the installer](download.md) on a Linux x86-64 server and choose **2 Resumable desktop**. The host needs read and write access to `/dev/kvm`, cgroup v2 and systemd 254 or later. The installer checks the host and prepares Firecracker and the desktop image. For a new installation, leave at least 3 GiB for `/opt` and 12 GiB for `/var/lib`.

<a name="windows"></a>

## Connect from Windows

Open the [private HTTPS console](interactive-installation.md#lan-access) in your browser. On a shared installation choose **Sandboxes → New sandbox → Graphical desktop**. If Windows is also available, select **Linux desktop**. Choose resolution and idle hibernation, then open the desktop. To keep the terminal and graphical tools in a single development environment, select a [compatible image and enable its display](agent-workspaces.md#project-work). A file-backed project saves its files. Only a memory desktop preserves running windows. For a standalone desktop service, use its desktop creation screen. New desktops open without an editor window. Resuming a desktop brings back the windows you left open.

The default policy allows up to two local VMs, shared with Firecracker command sandboxes and prebooted VMs. Check the status and expiry of other sandboxes on this page if capacity is occupied. Each running desktop supports up to four viewers. In one browser profile, the newest tab takes input and the others become view-only. Close all viewers before hibernating.

### If you need an SSH tunnel

For a loopback-only installation, forward the desktop port from Windows and sign in with the desktop instance token. A cluster instance token stays scoped to its cluster.

In **Windows PowerShell**, replace `user@linux-host` with your Linux SSH login and hostname. Keep the terminal open once connected.

```powershell
ssh -N -L 127.0.0.1:17892:127.0.0.1:17892 -o ExitOnForwardFailure=yes -o ServerAliveInterval=30 user@linux-host
```

1. In Windows, open the [desktop page](http://127.0.0.1:17892/desktop/). A browser running directly on the server can use the same link without the tunnel.
2. Enter the instance token. If you installed the service, the administrator can find it in `/etc/goldenhoop-desktop/token` on Linux. Keep the token in the input field and hide it in screenshots.
3. Choose **Create desktop** and save the **workspace ID**. When the status reads **Ready to connect**, choose **Connect desktop** and open the one-time link below it. You should see a Linux desktop.

If you lose the ID, look under **Cloud desktops** in the [console](http://127.0.0.1:17892/console/). You can resume a saved workspace there.

To shorten startup for a new desktop, an administrator can [preboot a fresh VM](sandbox-pools.md#desktop). Your display starts after claim and retains the original expiry. To continue a previous session, [resume the saved workspace](#resume).

<a name="controls"></a>

## Use the mouse, keyboard and browser

Click inside the desktop to direct keyboard input to it. Open a text editor and type a line. Leave the window open to test resuming later. For shortcuts intercepted by Windows or the browser, use the remote application's menus.

Desktops start offline. Ask an administrator to [allow specific destinations](agent-workspaces.md#network-and-browser-control) and renew access after each resume. To automate clicks, typing and screenshots, use the [desktop SDK](clients.md#desktop-sdk).

<a name="resume"></a>

## Hibernate and resume

**In the unified console**, close every viewer. Under **Storage → Recovery points → Hibernate and save**, select a sandbox that supports hibernation and confirm. Wait for **Ready to resume** before leaving. You can also select **Hibernate** in the sandbox. Choose **Wake sandbox** to continue in the same windows with the same logical sandbox ID. A graphical development sandbox can save project files and caches but does not capture running programs.

Each desktop snapshot supports a single wake. The **Used snapshots** section lists snapshots that still occupy storage. To keep your current windows, hibernate again first. After the resumed instance has been collected, select **Clean up used snapshot**, check the time and ID, and confirm only if you no longer need it. A snapshot still in use cannot be collected.

**If you use SSH forwarding and the standalone desktop page**, follow these steps.

1. Close the tab showing the remote screen. On the control page, select **Hibernate**. Wait for **Hibernated** before disconnecting SSH. Closing the viewer alone can leave the desktop running.
2. Next time, reconnect SSH and open the desktop page. Enter your token and saved workspace ID. Choose **Check status**, then **Resume** if hibernated.
3. Wait for **Ready to connect** and select **Connect desktop** again. Check the editor and the text you left in it. The workspace ID stays the same. Each resume gives you a new sandbox ID and viewer link.

The default lifetime is 20 minutes per run. For automatic hibernation, choose an idle interval under **Resources and lifetime** when creating a Linux desktop. SDKs accept 30 to 1080 seconds, reserving 60 seconds each for startup and snapshot creation. A connected viewer, active foreground work or new input can interrupt the idle countdown. Hibernate manually as the deadline approaches.

Hibernation snapshots are kept by default. A configured retention deadline permanently deletes the saved desktop when it expires. To remove it yourself, find the resumable snapshot under **Storage → Recovery points** and select **Delete**. Save any files you need first.

<a name="replay"></a>

## Record and replay

Select **Start recording** in the viewer. Before entering sensitive information, select **Mask screen** to record a black screen. Stop and select **Replay** to move along the timeline. Each recording is limited to about ten minutes or 128 MiB.

Choose **Save recording** to download the WebM video and **Save timeline** for the JSON timeline. The page keeps recordings for 15 minutes and clears them when closed. You manage the downloaded files.

For broken links or a stalled resume, [troubleshoot the desktop](troubleshooting.md#desktop). Before restarting or moving the host, follow the [desktop maintenance procedure](operations.md#desktop-maintenance).
