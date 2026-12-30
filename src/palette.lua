local bin = __RBOX__
local clouds = {"azure","aws","gcp","blaxel","sprites","render","vercel","freestyle"}
local names = {manager="Main manager",azure="Azure",aws="AWS",gcp="Google Cloud",
  blaxel="Blaxel",sprites="Fly Sprites",render="Render",vercel="Vercel",freestyle="Freestyle"}
local function run(cmd)
  local r,err = rex.exec(cmd,{timeout=10})
  if not r or not r.ok then error(err or r.stderr or "Rex command failed") end
  return rex.json.decode(r.stdout)
end
local function layout(title,args,keep)
  local argv={bin}
  for _,v in ipairs(args) do table.insert(argv,v) end
  return {block={flavor="com.superlogical.terminal.shell",label=title,
    options={command=argv,exit={on_completion=not keep}}}}
end
local function panel(page)
  local sid
  for _,s in ipairs(rex.call("session.list",{}).sessions or {}) do
    if s.label=="Manager" then
      if sid then error("Multiple Manager sessions") end
      sid=s.session_id
    end
  end
  if not sid then
    sid=rex.call("session.create",{label="Manager",initial_windows={{window_label=names.manager,layout=layout(names.manager,{"rex","panel","manager"})}}}).session_id
  end
  assert(rex.call("session.attach",{session_id=sid}))
  local windows={}
  for _,w in ipairs(rex.call("session.view",{session_id=sid}).windows or {}) do
    windows[w.label or ""]=w.window_id
  end
  if not windows[names.manager] then error("Manager session belongs to another project") end
  local function add(p)
    local title=names[p]
    if not windows[title] then
      local w=rex.call("session.new_window",{session_id=sid,window_label=title,focus=false,layout=layout(title,{"rex","panel",p})})
      windows[title]=w.window_id
    end
  end
  if page=="manager" then
    for _,row in ipairs(run({bin,"status","--offline","--json"}).accounts or {}) do
      if names[row.provider] then add(row.provider) end
    end
  else add(page) end
  return sid,windows[names[page]]
end
local origin
local function select_window(sid,wid)
  rex.call("session.focus_window",{session_id=sid,window_id=wid})
  if origin=="palette" or origin=="key" then
    local ok,why=pcall(rex.client.queue,"session.select",{session_id=sid,window_id=wid})
    if not ok then rex.log(tostring(why)) end
  end
  return {session_id=sid,window_id=wid}
end
local function launch(title,args)
  local sid=panel("manager")
  local w=rex.call("session.new_window",{session_id=sid,window_label=title,layout=layout(title,args,true)})
  return select_window(sid,w.window_id)
end
local function pick()
  local items={}
  for _,p in ipairs(clouds) do table.insert(items,{id=p,title=names[p],icon="server"}) end
  return rex.ui.pick{title="Cloud provider",items=items}
end
local function input(title,hint)
  local v=rex.ui.input{title=title,placeholder=hint}
  if v and v~="" then return v end
end
local function action(key,title,fn)
  rex.action{name="rbox_"..key,title="Rbox: "..title,keywords="rbox fleet sandbox cloud",run=function(ctx) origin=ctx.origin; return fn() end}
end
action("manager","Open Manager",function() return select_window(panel("manager")) end)
action("accounts","Accounts and Credits",function() return launch("Accounts",{"status","--refresh"}) end)
action("provider","Open Provider…",function()
  local p=pick()
  if p then return select_window(panel(p)) end
end)
action("connect","Connect Provider…",function()
  local p=pick()
  if not p then return end
  local args={"login",p}
  if p=="sprites" or p=="render" then
    local id=input("Account",p=="sprites" and "Fly organization" or "Render workspace ID")
    if not id then return end
    args={"login",p,"--account",id}
  end
  panel(p)
  return launch("Connect "..names[p],args)
end)
action("project","New Project…",function() return launch("New project",{"init"}) end)
local function target()
  local host=input("Coordinator Rex host","Registered label or local")
  if not host then return end
  local f=input("Fleet on "..host,"project/build")
  return host,f
end
action("fleet","New Fleet…",function()
  local host,f=target()
  if f then return launch("New fleet",{"rex","manage",host,f,"create"}) end
end)
action("worker","Add Worker…",function()
  local host,f=target()
  if not f then return end
  local p=pick()
  if p then return launch("Add worker",{"rex","manage",host,f,"allocate",p}) end
end)
for _,key in ipairs({"sleep","wake"}) do
  local sleep=key=="sleep"
  local title=sleep and "Sleep Workers" or "Wake Workers"
  action(key,title.."…",function()
    local host,f=target()
    if not f then return end
    local n=sleep and "0" or input("Azure worker count","2")
    if not n then return end
    local confirm=rex.ui.pick{title=title.." on "..host.." / "..f.." ("..n.." running, Azure billing applies)",items={{id="cancel",title="Cancel"},{id="apply",title=title}}}
    if confirm=="apply" then return launch(title,{"rex","manage",host,f,"scale",n}) end
  end)
end
