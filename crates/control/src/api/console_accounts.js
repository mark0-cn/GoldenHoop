// Account and token sign-in share the same console. Never persist a bearer
// or include a password, email proof or temporary credential in a URL.
const $=id=>document.getElementById(id);
function node(name,text,cls){
  const n=document.createElement(name);
  if(text!==undefined)n.textContent=text;
  if(cls)n.className=cls;
  return n;
}
const formError={
  login_failed:"邮箱或密码不正确，或账号尚未激活。请重试或联系管理员。",
  invalid_email:"请输入完整的企业邮箱地址。",
  invalid_login_input:"请检查填写的内容后重试。",
  password_length:"密码长度应为 15 至 128 个字符，可以使用短语。",
  password_reused:"新密码不能与当前密码相同。",
  email_domain:"该邮箱不属于允许的企业域名。",
  link_expired:"链接已过期、已使用或已失效，请重新申请。",
  account_exists:"此邮箱已有账号，请在账号列表中管理。",
  signup_closed:"暂未开放注册，请联系管理员开通账号。",
  mail_not_ready:"请先配置企业域名、发件邮箱和 SMTP 授权码。",
  login_throttled:"尝试过于频繁，请稍后重试。",
  mail_failed:"无法连接发信服务。请核对服务器、端口、发件账号和授权码。",
  mail_tls:"无法建立安全连接，请核对服务器证书、端口和加密方式。",
  mail_auth:"SMTP 认证失败，请核对账号、授权码和邮箱的 SMTP 权限。",
  mail_timeout:"SMTP 响应超时，请先查看收件箱或发信日志，避免重复发送。",
  mail_temporary:"SMTP 服务暂时拒绝请求，请稍后重试。",
  mail_rejected:"SMTP 服务器拒绝邮件，请检查发件权限、收件地址和投递策略。",
  test_recipient_restricted:"请先设置企业域名，或将测试邮件发送给发件邮箱。",
  relay_secret_required:"变更服务器或发件人时，请重新输入 SMTP 授权码。",
  settings_changed:"另一位管理员已更新设置。请刷新后再试。",
  access_denied:"当前账号没有执行此操作的权限。"
};
// A tab nonce has no authority by itself. The second proof is an HttpOnly
// cookie sent only to /console/auth/restore. Never persist raw credentials.
const resumeKey="goldenhoop.console.tab.v1."+location.pathname;
export function remember(proof){
  try{
    if(!proof){sessionStorage.removeItem(resumeKey);return}
    const {id,tab}=proof;
    if(/^[0-9a-f-]{36}$/.test(id)&&/^[0-9a-f]{64}$/.test(tab))
      sessionStorage.setItem(resumeKey,JSON.stringify({id,tab}));
  }catch{/* Private browser settings may disallow storage. */}
}
export async function restore(){
  let proof;
  try{proof=JSON.parse(sessionStorage.getItem(resumeKey))}catch{remember();return}
  if(!proof)return;
  try{return await authRequest("restore",{id:proof.id,tab:proof.tab})}
  catch(err){
    if([400,401,403,404].includes(err.status)){
      remember();
      throw new Error("上次登录已失效，请重新登录。");
    }
    throw new Error("暂时无法恢复登录。请刷新重试，或重新登录。");
  }
}
export async function authRequest(action,body,credential,keepalive=false) {
  if(!window.isSecureContext)throw new Error("请通过 HTTPS 连接工作台。");
  const headers={"X-GoldenHoop-Console":"1","Accept":"application/json"};
  if(body!==undefined)headers["Content-Type"]="application/json";
  if(credential)headers.Authorization="Bearer "+credential;
  if(action==="login")headers["X-GoldenHoop-Resume"]="1";
  const credentials=["login","restore","password","logout"].includes(action)?"same-origin":"omit";
  let res;
  try {
    res=await fetch(new URL("auth/"+action,location.href),{
      method:body===undefined?"GET":"POST",headers,body:JSON.stringify(body),
      mode:"same-origin",credentials,cache:"no-store",referrerPolicy:"no-referrer",
      redirect:"error",keepalive,signal:AbortSignal.timeout(30000)
    });
  }catch{throw new Error(action==="send-test"?"未能确认提交结果，请先检查投递记录和收件箱。":"暂时无法连接登录服务，请稍后重试。")}
  const data=await res.json().catch(()=>null);
  if(!res.ok||!data){
    const err=new Error(formError[data?.code]||"登录服务暂时不可用，请重试。");
    err.status=res.status;
    throw err;
  }
  return data;
}
function btn(text,fn,style="auth-link") {
  const b=node("button",text,style);b.type="button";b.onclick=fn;return b;
}
function visible(field){
  const b=btn("",()=>{field.type=field.type==="password"?"text":"password";update()},"eye-toggle");
  const svg=document.createElementNS("http://www.w3.org/2000/svg","svg");
  svg.setAttribute("viewBox","0 0 24 24");svg.setAttribute("fill","none");svg.setAttribute("stroke","currentColor");
  svg.setAttribute("stroke-width","1.8");svg.setAttribute("stroke-linecap","round");svg.setAttribute("aria-hidden","true");
  const line=document.createElementNS(svg.namespaceURI,"path");
  svg.append(line);b.append(svg);
  function update(){
    const show=field.type==="text";
    b.setAttribute("aria-label",show?"隐藏密码":"显示密码");
    b.setAttribute("aria-pressed",String(show));b.setAttribute("aria-controls",field.id);
    line.setAttribute("d","M2 12Q12 -3 22 12Q12 27 2 12Z M15 12a3 3 0 1 0 -6 0a3 3 0 1 0 6 0"+(show?" M3 3L21 21":""));
  }
  update();return b;
}
function input(parent,id,label,type="text",complete="off",placeholder=""){
  const box=node("div",undefined,"account-field");
  const text=node("label",label);text.htmlFor=id;
  const el=node("input");el.name=el.id=id;el.type=type;
  el.required=true;el.autocomplete=complete;el.autocapitalize="none";el.spellcheck=false;
  el.setAttribute("autocorrect","off");el.placeholder=placeholder;el.enterKeyHint="next";
  box.append(text);
  if(type==="password"){
    const wrap=node("div",undefined,"password-field");wrap.append(el,visible(el));box.append(wrap);
    if(complete==="new-password"){el.minLength=15;el.maxLength=128;}
  }else{
    if(type==="email"){el.maxLength=254;el.inputMode="email"}
    box.append(el);
  }
  parent.append(box);return el;
}
function passwordPair(form,base,register=false){
  const first=input(form,base+"New",register?"设置密码":"新密码","password","new-password","15 至 128 个字符");
  const repeat=input(form,base+"Repeat",register?"确认密码":"确认新密码","password","new-password","再次输入新密码");
  repeat.enterKeyHint="done";
  const verify=()=>{
    const match=first.value===repeat.value;
    repeat.setCustomValidity(match?"":"两次输入的密码不一致。");
    repeat.setAttribute("aria-invalid",String(!match));
    return match;
  };
  for(const el of [first,repeat])el.addEventListener("input",()=>{repeat.setCustomValidity("");repeat.removeAttribute("aria-invalid")});
  repeat.addEventListener("blur",()=>{if(repeat.value)verify()});
  return ()=>{if(!verify()){repeat.focus();repeat.reportValidity();return null;}return first.value};
}
function submit(form,label,pending,action,problem){
  const b=node("button",label,"primary");b.type="submit";form.append(b);
  form.onsubmit=async e=>{
    e.preventDefault();
    if(b.disabled)return;
    problem.textContent="";
    b.disabled=true;b.ariaBusy="true";b.textContent=pending;
    try{await action()}catch(err){problem.textContent=err.message}
    finally{b.disabled=false;b.removeAttribute("aria-busy");b.textContent=label}
  };
  return b;
}
export function signIn(options,ticket,enter){
  const error=$("loginError"),status=$("loginStatus"),area=$("emailArea"),old=$("authenticate");
  const modes=$("loginModes");
  let address="";
  let serial=0;
  function show(mode,hint="",focus=true){
    const seq=++serial;
    if(!["activate","reset"].includes(mode))ticket=null;
    old.hidden=mode!=="token";area.hidden=!old.hidden;
    modes.hidden=!(mode==="login"||mode==="token");
    $("useToken").setAttribute("aria-pressed",String(mode==="token"));
    $("useEmail").setAttribute("aria-pressed",String(mode==="login"));
    $("secret").value="";
    status.textContent=hint;error.textContent="";
    area.replaceChildren();
    if(!old.hidden){if(focus)$("secret").focus();return}
    const form=node("form");form.method="post";form.id="emailLogin";
    const heading=node("h1",({login:"登录工作台",register:"创建账号",activate:"激活账号",forgot:"找回密码",
      reset:"设置新密码",change:"设置登录密码",resend:"重新发送激活邮件"})[mode]);
    heading.tabIndex=-1;form.append(heading);
    const suffix=options.domain?"@"+options.domain:"";
    const message=({register:"请使用"+(suffix?" "+suffix+" ":"")+"企业邮箱，注册后请查收激活邮件。",
      change:"首次登录，请把临时密码更换为你的专用密码。",activate:"确认后即可使用注册时填写的邮箱和密码登录。",
      reset:"设置成功后，原密码和其他登录会话将失效。",forgot:"输入注册邮箱，我们会向已激活的账号发送重置链接。",
      resend:"输入注册邮箱，原激活链接会失效。"})[mode];
    if(message)form.append(node("small",message));
    const needsAddress=!["reset","activate"].includes(mode);
    const mail=needsAddress?input(form,"email","企业邮箱","email","username",suffix?"name"+suffix:"请输入邮箱地址"):null;
    if(mail){mail.value=address;mail.oninput=()=>{address=mail.value.trim()};if(mode==="change")mail.readOnly=true}
    const current=["login","change"].includes(mode)?input(form,"password",mode==="change"?"临时密码":"密码",
      "password","current-password","请输入密码"):null;
    if(current)current.enterKeyHint=mode==="change"?"next":"done";
    const pair=["register","change","reset"].includes(mode)?passwordPair(form,"login",mode==="register"):null;
    const links=node("div",undefined,"login-links");
    const link=(text,next)=>links.append(btn(text,()=>show(next)));
    const label=({login:"登录",register:"注册并发送激活邮件",forgot:"发送重置邮件",resend:"发送激活邮件",
      change:"保存密码并登录",activate:"确认激活",reset:"更新密码"})[mode];
    submit(form,label,mode==="login"?"正在登录…":"正在提交…",async()=>{
      status.textContent="";
      if(mail)address=mail.value.trim();
      const next=pair?.();if(pair&&!next)return;
      const body={};
      if(mail)body.email=address;
      if(current)body.password=current.value;
      if(mode==="change")body.new_password=next;
      else if(next)body.password=next;
      if(mode==="activate"||mode==="reset")body.code=ticket?.code;
      const action=mode==="change"?"login":mode;
      const reply=await authRequest(action,body);
      if(seq!==serial){
        if(reply.session)authRequest("logout",{},reply.session).catch(()=>{});
        return;
      }
      if(reply.requires_password_change){
        const temp=current.value;show("change");$("password").value=temp;return;
      }
      if(reply.session){
        form.reset();
        try {await enter(reply)}catch {show("login");error.textContent="无法加载账号权限，请重新登录。";}
        return;
      }
      const success=({reset:"密码已更新，请重新登录。",activate:"账号已激活，请登录。",forgot:"如该邮箱已激活，请查收重置邮件。",
        register:"如果该邮箱可注册，请查收激活邮件。",resend:"如果账号尚未激活，请查收新邮件。"})[mode];
      show("login",success);
      if(mode==="register"||mode==="resend")status.append(" ",btn("重新发送",()=>show("resend")));
    },error);
    if(mode==="login"){
      if(options.registration)link("注册账号","register");
      else links.append(node("small","请联系管理员开通账号"));
      if(options.reset)link("忘记密码？","forgot");
    }else link("返回登录","login");
    area.append(form,links);
    if(focus)(mail&&!address?mail:heading).focus();
  }
  $("useEmail").onclick=()=>show("login");
  $("useToken").onclick=()=>show("token");
  show(ticket?.action||"login","",false);
  return {reset:(hint="")=>{address="";show("login",hint,false)}};
}


// Public operations stay in this module. Administrator calls use the
// original session, so a delayed reply never renders in a later login.
const permission=role=>role==="developer"?"开发者":"只读";
const toDate=value=>value?new Date(value).toLocaleString("zh-CN",{hour12:false}):"尚未登录";
const itemState=user=>!user.enabled?"已停用":!user.activated?"待激活":
  user.temporary_until?(Date.parse(user.temporary_until)>Date.now()?"首次登录需改密":"临时密码过期"):"正常";

export function changePassword({openPanel,panels,call,disconnect,identity}){
  const form=node("form",undefined,"auth-form");form.method="post";
  const email=input(form,"myEmail","企业邮箱","email","username");
  email.value=identity.email;email.readOnly=true;
  const current=input(form,"previousPassword","当前密码","password","current-password");
  const pair=passwordPair(form,"change");
  const error=node("p");error.role="alert";
  form.append(node("small","保存后所有设备都需要重新登录。"),error);
  submit(form,"保存新密码","正在保存…",async()=>{
    const next=pair();if(!next)return;
    await call("password",{email:identity.email,password:current.value,new_password:next});
    form.reset();await panels.close();disconnect("密码已更新，请重新登录。");
  },error);
  form.append(btn("取消",panels.back,"form-cancel"));
  openPanel("修改密码",form);
}

function policyForm(ctx,cfg,canConfigure){
  const {call,notice,panels,refresh,openPanel}=ctx;
  const group=node("div",undefined,"account-settings"),form=node("form",undefined,"auth-form");
  form.method="post";
  const domain=input(form,"mailDomain","允许的企业邮箱域名","text","off","example.com");
  domain.value=cfg.domain;domain.required=false;
  form.append(node("small","只接受完整域名匹配。关闭自助注册后，管理员仍可为该域名开通账号。"));
  const SMTP=node("div",undefined,"columns");
  const host=input(SMTP,"relayHost","SMTP 服务器","text","off","smtp.exmail.qq.com");
  const type=node("select");type.id="relayPort";
  for(const [v,t] of [[465,"465 · TLS"],[587,"587 · STARTTLS"]])type.add(new Option(t,v));
  const label=node("label","端口与加密");label.htmlFor=type.id;label.append(type);SMTP.append(label);
  type.value=String(cfg.port);host.value=cfg.host;host.required=false;form.append(SMTP);
  const sender=input(form,"mailSender","发件邮箱","email","off","请输入发件邮箱");
  sender.value=cfg.sender;sender.required=false;
  const login=input(form,"mailUser","SMTP 账号（可选）","text","off","默认与发件邮箱相同");
  login.value=cfg.username;login.required=false;
  const secret=input(form,"mailSecret","SMTP 授权码","password","off",cfg.configured?"留空则保留现有授权码":"由邮箱管理员提供");
  secret.required=false;secret.maxLength=512;
  const ttl=input(form,"mailLifetime","邮件链接有效期（分钟）","number");
  ttl.min=5;ttl.max=60;ttl.value=cfg.minutes;
  const enabled=node("input");enabled.type="checkbox";enabled.checked=cfg.registration;enabled.id="allowSignup";
  const toggle=node("label","允许企业邮箱自助注册");toggle.htmlFor=enabled.id;toggle.prepend(enabled);
  form.append(toggle);
  const clear=node("input");clear.type="checkbox";clear.id="removeRelay";
  if(cfg.configured){
    const remove=node("label","移除已保存的授权码，同时关闭自助注册和邮件找回");remove.htmlFor=clear.id;remove.prepend(clear);form.append(remove);
    clear.onchange=()=>{if(clear.checked){enabled.checked=false;secret.value=""}secret.disabled=enabled.disabled=clear.checked};
  }
  if(!canConfigure){
    for(const e of [host,type,sender,login,secret,enabled,clear])e.disabled=true;
    form.append(node("small","此安装缺少服务凭据加密密钥，邮件配置暂不可用。"));
  }
  const err=node("p");err.role="alert";form.append(err);
  submit(form,"保存设置","正在保存…",async()=>{
    const body={domain:domain.value.trim(),registration:enabled.checked,host:host.value.trim(),port:Number(type.value),
      sender:sender.value.trim(),username:login.value.trim(),password:secret.value,minutes:Number(ttl.value),
      clear:clear.checked,revision:cfg.revision};
    await call("settings",body);secret.value="";await panels.close();await refresh();notice("注册与邮件设置已保存");
  },err);
  form.append(btn("取消",panels.back,"form-cancel"));group.append(form);
  openPanel("注册与邮件",group);
}
const templateNames={test:"发信测试",activate:"激活账号",reset:"重置密码"};
const reasons={
  account_missing:"收件邮箱尚未注册",not_activated:"账号尚未激活",account_disabled:"账号已停用",
  already_activated:"账号已经激活",login_unavailable:"发信服务暂不可用"
};
function mailPanel(ctx,settings,templates,send){
  const {openPanel,panels,refresh,call,notice}=ctx;
  const form=node("form",undefined,"auth-form mail-form");form.method="post";
  const choose=node("select");choose.id="mailTemplate";
  const heading=node("label","邮件类型");heading.htmlFor=choose.id;
  for(const item of templates)choose.add(new Option(templateNames[item.preview.template],item.preview.template));
  choose.value=send?"test":"activate";
  const subject=node("strong"),body=node("pre"),caption=node("small");
  const preview=node("div",undefined,"mail-paper");preview.append(subject,body);
  const render=()=>{
    const item=templates.find(t=>t.preview.template===choose.value);
    const letter=send?item.sample:item.preview;
    subject.textContent=letter.subject;body.textContent=letter.body;
    caption.textContent=send?"只发送一封测试邮件，不创建账号，也不会生成有效链接。":
      "预览不会发信。正式邮件中的一次性链接在 "+settings.minutes+" 分钟内有效。";
  };
  choose.onchange=render;render();
  let address;
  if(send){
    const hint=node("small",settings.domain?"可发送给 @"+settings.domain+" 下的邮箱，无需注册。":"未设置企业域名时，只能试发给发件邮箱。");
    hint.id="testMailHint";form.append(hint);
    address=input(form,"testMailAddress","收件邮箱","email","off",settings.domain?"name@"+settings.domain:settings.sender);
    address.setAttribute("aria-describedby",hint.id);
    address.enterKeyHint="send";
    if(!settings.domain)address.value=settings.sender;
  }
  form.append(heading,choose,caption,preview);
  if(send){
    const error=node("p");error.role="alert";form.append(error);
    const cancel=btn("取消",panels.back,"form-cancel");
    submit(form,"发送测试邮件","正在发送…",async()=>{
      const email=address.value.trim();
      address.readOnly=true;choose.disabled=cancel.disabled=true;
      let result;
      try{
        result=await call("send-test",{email,template:choose.value,revision:settings.revision});
      }finally{
        address.readOnly=false;choose.disabled=cancel.disabled=false;
        if(!result)await refresh();
      }
      if(form.isConnected)await panels.close();
      await refresh();
      notice("SMTP 服务器已接受发往 "+email+" 的测试邮件，请检查收件箱。"+(result.logged?"":"记录未能保存，请勿重复提交。"));
    },error);
    form.append(cancel);
  }else{
    form.onsubmit=e=>e.preventDefault();
    form.append(btn("关闭",panels.back,"form-cancel"));
  }
  openPanel(send?"发送测试邮件":"邮件模板预览",form);
}

function deliveryLog(ctx,events){
  const {table}=ctx;
  const legacy={activation_sent:"activate",activation_failed:"activate",reset_sent:"reset",reset_failed:"reset"};
  const items=events.filter(e=>e.template||legacy[e.action]);
  const log=node("details",undefined,"mail-history");
  log.append(node("summary","邮件投递记录 · "+items.length+" 条"));
  log.append(node("small","取自最近 100 条账号事件。已提交表示 SMTP 服务器已接受邮件，收件结果以邮箱为准。"));
  log.append(table(["时间","收件邮箱","邮件类型","状态","详情"],items.map(e=>{
    const skipped=e.action==="mail_skipped", ok=e.action.endsWith("_sent");
    const kind=e.template||legacy[e.action];
    const title=(e.action.startsWith("test_")&&kind!=="test"?"测试 · ":"")+templateNames[kind];
    const state=node("span",skipped?"未发送":ok?"已提交":"发送失败","badge "+(skipped?"warn":ok?"good":"bad"));
    const detail=ok?"SMTP 服务器已接受":reasons[e.reason]||formError[e.reason]||"请检查发信配置或邮件服务日志。";
    return [toDate(e.at),e.email,title,state,detail];
  }),"暂无邮件投递记录。测试 SMTP 连接不会发送邮件。"));
  return log;
}

export async function directory(ctx){
  const {call,button,table,group,openPanel,confirmAction,refresh,notice,panels,copyButton}=ctx;
  const {users,settings,can_configure_mail,events,templates}=await call("admin");
  const section=node("div",undefined,"directory wb-stack");
  function showSecret(result){
    const box=node("div",undefined,"wb-stack"),wrap=node("div",undefined,"auth-form");
    const temporary=input(wrap,"initialPassword","临时密码","password","off");
    temporary.value=result.temporary_password;temporary.readOnly=true;
    const copy=copyButton("复制临时密码",result.temporary_password);
    box.append(node("strong",result.user.email),wrap,node("small","仅此处显示一次。请通过安全渠道交给本人，须在 "+toDate(result.user.temporary_until)+" 前登录并更换密码。"),
      group("actions",copy,button("完成",()=>panels.close(),"primary")));
    openPanel("账号已就绪",box);
  }
  function create(){
    const f=node("form",undefined,"auth-form");f.method="post";
    const mail=input(f,"createEmail","企业邮箱","email","off",settings.domain?"name@"+settings.domain:"请输入邮箱地址");
    const err=node("p");err.role="alert";f.append(node("small","新账号只能查看自己的项目。开通后会生成一次性临时密码，无需收取邮件。"),err);
    submit(f,"创建账号","正在创建…",async()=>{
      const result=await call("create",{email:mail.value.trim()});
      await panels.close();showSecret(result);await refresh();
    },err);
    f.append(btn("取消",panels.back,"form-cancel"));
    openPanel("创建账号",f);
  }
  async function change(user,next){
    const web=next.network_limit!==user.network_limit;
    const action=web?"修改联网权限":next.enabled!==user.enabled?(next.enabled?"启用":"停用"):next.role==="developer"?"授予开发权限":"改为只读";
    if(!await confirmAction(user.email+" · "+action+"。此账号的现有登录将失效，已保存的项目会保留。",action))return;
    await call("update",{id:user.id,role:next.role,enabled:next.enabled,...(web?{network_limit:next.network_limit}:{})});
    await refresh();notice("账号权限已更新");
  }
  function webPermission(user){
    if(user.role!=="developer")return "—";
    const picker=node("select");
    picker.setAttribute("aria-label",user.email+" 的最高联网权限");
    for(const [value,title] of [["offline","仅离线"],["allowlist","最多白名单"],["public","允许公网"]])
      picker.append(new Option(title,value));
    const prior=user.network_limit||"public";
    picker.value=prior;
    picker.disabled=!user.enabled||!user.activated||!user.network_limit;
    picker.onchange=async()=>{
      picker.disabled=true;
      try{await change(user,{...user,network_limit:picker.value})}
      catch{notice("联网权限更新失败，请刷新后重试。",true)}
      finally{if(picker.isConnected){picker.value=prior;picker.disabled=false}}
    };
    return picker;
  }
  async function issue(u){
    if(!await confirmAction("为 "+u.email+" 重置临时密码？原密码与已登录会话都会失效。","重置密码"))return;
    const r=await call("temporary",{id:u.id});showSecret(r);await refresh();
  }
  const mailOpen=button("注册与邮件",()=>policyForm(ctx,settings,can_configure_mail));
  section.append(group("account-line",node("h2","成员账号 · "+users.length),group("actions",mailOpen,button("＋ 创建账号",create,"primary"))));
  const status=settings.registration?"已开放企业邮箱注册":"自助注册已关闭";
  const helper=group("wb-stack",node("strong",status+(settings.domain?" · @"+settings.domain:"")),
    node("small",settings.configured?"激活和找回密码的链接 "+settings.minutes+" 分钟内有效。":"尚未配置发信服务。可直接创建账号，用临时密码完成首次登录。"));
  const summary=group("box account-line",helper);
  const actions=group("actions");
  if(templates?.length)actions.append(button("模板预览",()=>mailPanel(ctx,settings,templates,false)));
  if(settings.configured)actions.append(button("测试 SMTP 连接",async()=>{
    try{await call("test",{})}finally{await refresh()}
    notice("发信服务器已验证，未发送测试邮件");
  }));
  if(settings.configured&&templates?.length)actions.append(button("发送测试邮件",()=>mailPanel(ctx,settings,templates,true),"primary"));
  summary.append(actions);
  section.append(summary);
  section.append(deliveryLog(ctx,events));
  const search=node("input");search.type="search";search.placeholder="按邮箱搜索";search.setAttribute("aria-label","按邮箱搜索");search.autocomplete="off";
  const slot=node("div");if(users.length)section.append(search);
  section.append(slot);
  function draw(){
    const selected=users.filter(u=>u.email.includes(search.value.trim().toLowerCase()));
    const rows=selected.map(u=>{
      const buttons=group("actions");
      if(u.enabled&&u.activated){
        const grant=u.role==="viewer";
        buttons.append(button(grant?"授予开发权限":"改为只读",()=>change(u,{...u,role:grant?"developer":"viewer"})),
          button("重置密码",()=>issue(u)));
      }
      buttons.append(button(u.enabled?"停用":"启用",()=>change(u,{...u,enabled:!u.enabled}),u.enabled?"danger":""));
      return [u.email,permission(u.role),webPermission(u),itemState(u),toDate(u.last_login),buttons];
    });
    slot.replaceChildren(table(["账号","权限","最高联网权限","状态","最近登录","操作"],rows,users.length?"未找到匹配的账号。":"暂无邮箱账号。点击「创建账号」为同事开通访问。"));
  }
  search.oninput=draw;draw();
  section.append(node("small","开发者只能管理自己的沙箱。新建时默认离线，最多可选上表允许的联网范围。公网仍通过网关，不能访问内网。"));
  const labels={login:"登录成功",created:"管理员开通",settings:"更新邮件设置",disabled:"账号停用",developer:"授予开发权限",viewer:"调整为只读",
    network_limit:"修改联网权限",temporary:"生成临时密码",activate:"激活成功",reset:"重置密码",password_changed:"修改密码",relay_ok:"SMTP 验证成功",relay_failed:"SMTP 验证失败"};
  const other=events.filter(e=>!e.template&&!e.action.match(/^(activation|reset)_(sent|failed)$/));
  const log=node("details");log.append(node("summary","登录与账号记录 · "+other.length+" 条"),
    table(["时间","账号","操作"],other.map(e=>[toDate(e.at),e.email||"系统",
      e.action==="relay_failed"&&formError[e.reason]?formError[e.reason]:labels[e.action]||"账号变更"]),"暂无记录"));
  section.append(log);return [section];
}
