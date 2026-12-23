// Keep the actual controls in memory so their input, listeners and focus survive
// a round trip. History entries contain only opaque IDs, never resource data.
export function panelNavigation(dialog, activity, failed) {
  const title = dialog.querySelector("#dialogTitle");
  const body = dialog.querySelector("#dialogBody");
  const error = dialog.querySelector("#dialogError");
  const backButton = dialog.querySelector("#panelBack");
  const closeButton = dialog.querySelector("#close");
  const frames = [];
  const current = () => frames.at(-1);
  let opener, traversal, version = 0;

  function remember(trigger) {
    const frame = current();
    if (!frame) opener = trigger;
    else if (body.contains(trigger)) frame.focus = trigger;
  }

  // Call before loading a child panel. A slow response must not reopen a
  // panel after the user dismissed it or switched sections.
  function guard() {
    const before = version;
    return () => before === version && !traversal;
  }

  function push(frame) {
    const id = crypto.randomUUID();
    frame.id = id;
    frame.url = location.href;
    history.pushState({goldenHoopPanel:id}, "");
    frames.push(frame);
    version++;
  }

  function render(frame) {
    title.textContent = frame.title;
    const parent = frames.at(-2);
    backButton.hidden = !parent;
    backButton.title = parent ? "返回「"+parent.title+"」" : "";
    closeButton.title = parent ? "关闭全部窗口" : "关闭";
    body.replaceChildren(...frame.nodes.filter(item=>item!=null));
    error.textContent = frame.error || "";
    if (!dialog.open) dialog.showModal();
    dialog.append(activity);
    const focus = frame.focus;
    (focus?.isConnected && !focus.disabled ? focus : title).focus({preventScroll:true});
    dialog.scrollTop = frame.scroll || 0;
  }

  function open(name, ...nodes) {
    const parent = current();
    if (parent) {
      parent.scroll = dialog.scrollTop;
      parent.error = error.textContent;
      parent.nodes = [...body.childNodes];
    }
    push({title:name,nodes});
    render(current());
    return current();
  }

  // Refreshing the active directory is an update, not a new visit.
  function replace(name, ...nodes) {
    const frame = current();
    if (!frame) return open(name,...nodes);
    Object.assign(frame,{title:name,nodes,scroll:dialog.scrollTop,error:"",focus:null});
    render(frame);
  }

  function unwind(depth) {
    version++;
    let changed = false;
    while (frames.length > depth) {
      const frame = frames.pop();
      if (frame.confirmation) {
        frame.confirmation.close(frame.accepted ? "confirmed" : "");
      } else {
        changed = true;
        if (frame.cleanup) Promise.resolve(frame.cleanup()).catch(failed);
      }
    }
    if (changed && current()) render(current());
    if (!current()) {
      if (dialog.open) dialog.close();
      document.body.append(activity);
      body.replaceChildren();
      error.textContent = title.textContent = "";
      backButton.hidden = true;
      if (opener?.isConnected && !opener.disabled) opener.focus({preventScroll:true});
      opener = undefined;
    }
    const done = traversal;
    traversal = undefined;
    done?.resolve();
  }

  function leave(depth) {
    if (traversal) return traversal.promise;
    if (frames.length <= depth) return Promise.resolve();
    if (location.href !== current().url || history.state?.goldenHoopPanel !== current().id) {
      unwind(depth);
      return Promise.resolve();
    }
    const pending = {};
    pending.promise = new Promise(resolve => { pending.resolve = resolve; });
    traversal = pending;
    history.go(depth - frames.length);
    return pending.promise;
  }

  const back = () => leave(Math.max(0,frames.length-1));
  const close = () => leave(0);
  function cancel(event) {
    event.preventDefault();
    back();
  }
  backButton.onclick = back;
  closeButton.onclick = close;
  dialog.oncancel = cancel;

  window.addEventListener("popstate", event => {
    const index = frames.findIndex(f => f.id === event.state?.goldenHoopPanel && f.url === location.href);
    if (frames.length) unwind(index + 1);
    // Forward navigation or a reloaded page can point to an expired ID.
    // Never revive a submitted form, a closed terminal or a secret.
    if (index < 0 && event.state?.goldenHoopPanel) history.replaceState(null,"");
  });

  function confirm(modal, cancelButton, acceptButton) {
    return new Promise(resolve => {
      const frame = {confirmation:modal,accepted:false};
      push(frame);
      modal.oncancel = cancel;
      cancelButton.onclick = back;
      acceptButton.onclick = () => {
        if (traversal) return;
        frame.accepted = true;
        back();
      };
      modal.onclose = () => {
        modal.remove();
        resolve(modal.returnValue === "confirmed");
      };
      modal.showModal();
    });
  }

  return {open,replace,back,close,guard,remember,confirm,current,
    onClose:cleanup => { current().cleanup = cleanup; },
    reset:() => unwind(0)};
}
