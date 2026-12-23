// Capture only the guest canvas. Never include viewer tickets, typed keys or clipboard data.
export function setup(rfb) {
  const node = id => document.getElementById(id);
  const screen = node("screen");
  const button = node("record");
  const mask = node("privacy");
  const replay = node("replay");
  const info = node("recordStatus");
  const dialog = node("movie");
  const video = dialog.querySelector("video");
  const timeline = node("timeline");
  const links = [node("saveMovie"), node("saveEvents")];
  const type = "video/webm";
  if (!globalThis.MediaRecorder?.isTypeSupported(type) || !HTMLCanvasElement.prototype.captureStream) {
    info.textContent = "当前浏览器未提供 WebM 录像";
    return;
  }
  let active;
  let connected = true;
  let expiry;
  button.disabled = false;
  info.textContent = "仅本页暂存，回放保留 15 分钟";
  function erase() {
    clearTimeout(expiry);
    dialog.close();
    video.pause();
    video.removeAttribute("src");
    video.load();
    for (const link of links) {
      if (link.hasAttribute("href")) URL.revokeObjectURL(link.href);
      link.removeAttribute("href");
    }
    timeline.replaceChildren();
    replay.hidden = true;
    info.textContent = "仅本页暂存，回放保留 15 分钟";
  }
  function start() {
    const source = screen.querySelector("canvas");
    if (!source?.width || !source.height) return;
    if (!replay.hidden && !confirm("开始新的录像将清除上一次回放，是否继续？")) return;
    erase();
    const output = document.createElement("canvas");
    // WebM encoders may reject tiny framebuffers during a display resize.
    output.width = Math.max(16,source.width);
    output.height = Math.max(16,source.height);
    const context = output.getContext("2d", {alpha:false});
    const stream = output.captureStream(10);
    const recorder = new MediaRecorder(stream, {mimeType:type, videoBitsPerSecond:2000000});
    const started = performance.now();
    const events = [];
    const parts = [];
    let total = 0;
    let hidden = false;
    let failed = false;
    const listeners = new AbortController();
    const elapsed = () => Math.round((performance.now()-started)/100)/10;
    function mark(event) {
      if (events.length < 3000) events.push({seconds:elapsed(),event});
    }
    function draw() {
      if (hidden) context.fillRect(0,0,output.width,output.height);
      else context.drawImage(source,0,0,output.width,output.height);
    }
    function finish() {
      if (recorder.state !== "inactive") recorder.stop();
      button.disabled = true;
    }
    for (const event of ["pointerdown","keydown","wheel"]) {
      screen.addEventListener(event, () => {
        if (!hidden && events.at(-1)?.seconds !== elapsed()) mark(({pointerdown:"鼠标",keydown:"键盘",wheel:"滚动"})[event]);
      }, {capture:true, signal:listeners.signal});
    }
    mask.onclick = () => {
      hidden = !hidden;
      draw();
      mark(hidden ? "遮挡画面" : "恢复画面");
      mask.textContent = hidden ? "恢复画面" : "遮挡画面";
    };
    recorder.ondataavailable = ({data}) => {
      if (data.size) {
        parts.push(data);
        total += data.size;
        if (total >= 128*1024*1024) finish();
      }
    };
    recorder.onerror = () => { failed = true; finish(); };
    recorder.onstop = () => {
      clearInterval(interval);
      clearTimeout(limit);
      stream.getTracks().forEach(t => t.stop());
      listeners.abort();
      active = null;
      button.disabled = !connected;
      button.textContent = "开始录像";
      mask.hidden = true;
      if (!parts.length || failed) { info.textContent = "未获得完整录像"; return; }
      mark("结束");
      const filename = "goldenhoop-" + Date.now();
      links[0].href = URL.createObjectURL(new Blob(parts,{type}));
      links[0].download = filename+".webm";
      links[1].href = URL.createObjectURL(new Blob([JSON.stringify(events)],{type:"application/json"}));
      links[1].download = filename+".json";
      video.src = links[0].href;
      for (const {seconds,event} of events) {
        const jump = document.createElement("button");
        jump.textContent = seconds+"s · "+event;
        jump.onclick = () => { video.currentTime = seconds; };
        timeline.append(jump);
      }
      replay.hidden = false;
      info.textContent = "录像将于 15 分钟后清除，关闭页面即清除";
      expiry = setTimeout(erase, 900000);
    };
    recorder.start(1000);
    active = finish;
    const interval = setInterval(() => {
      draw();
      info.textContent = (hidden ? "画面已遮挡" : "录制中") + " · " + Math.floor(elapsed()) + " 秒";
    },100);
    const limit = setTimeout(finish,600000);
    mask.hidden = false;
    mask.textContent = "遮挡画面";
    button.textContent = "停止录像";
    draw();
    mark("开始");
  }
  button.onclick = () => active ? active() : start();
  replay.onclick = () => dialog.showModal();
  node("closeMovie").onclick = () => dialog.close();
  dialog.onclose = () => video.pause();
  node("erase").onclick = erase;
  function bind(stream){
    connected=true;
    button.disabled=!!active;
    stream.addEventListener("disconnect",()=>{
      connected=false;
      button.disabled=true;
      active?.();
    },{once:true});
  }
  bind(rfb);
  window.addEventListener("pagehide", () => { active?.(); erase(); }, {once:true});
  return {bind};
}
