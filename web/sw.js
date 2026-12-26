// Never cache chats, credentials or API responses: /api/* and the live stream always go straight to
// the network. Page loads get an offline page. The app's own code (public, the same for everyone)
// is kept per version, so opening ZevBot doesn't download it again each time.
// live-updates v2
self.addEventListener("install", () => self.skipWaiting());
self.addEventListener("activate", event => event.waitUntil((async () => {
  await self.clients.claim();
  // A new version: background app pages reload into it, so none keeps running old code.
  for (const client of await self.clients.matchAll({type:"window"}))
    if (new URL(client.url).pathname === "/app" && client.visibilityState === "hidden") client.navigate(client.url).catch(()=>{});
})()));
const CODE=/^\/(?:boot|app|avatars|workspace)\.js$|^\/styles\.css$/;
async function code(request,url){
  const cache=await caches.open("zev-code");
  const kept=await cache.match(request);
  if(kept)return kept;
  const fresh=await fetch(request);
  if(fresh.ok&&!fresh.redirected){
    const copy=fresh.clone();
    // Only the newest version of each file stays.
    (async()=>{
      for(const old of await cache.keys())if(new URL(old.url).pathname===url.pathname)await cache.delete(old);
      await cache.put(request,copy);
    })().catch(()=>{});
  }
  return fresh;
}
self.addEventListener("fetch",event=>{
  const url=new URL(event.request.url);
  if(event.request.method==="GET"&&url.origin===self.location.origin&&CODE.test(url.pathname)&&/^\?v=[0-9a-f]{16}$/.test(url.search))
    return event.respondWith(code(event.request,url).catch(()=>fetch(event.request)));
  if(event.request.mode!=="navigate"||new URL(event.request.url).origin!==self.location.origin)return;
  event.respondWith(fetch(event.request).catch(()=>new Response('<!doctype html><meta name="viewport" content="width=device-width"><title>ZevBot</title><body style="background:#171717;color:#ececec;font:18px system-ui;padding:32px"><h1>ZevBot is offline</h1><p>Reconnect to open your private workspace.</p>',{status:503,headers:{"Content-Type":"text/html; charset=utf-8","Cache-Control":"no-store"}})));
});
self.addEventListener("push", event => event.waitUntil((async () => {
  let data; try { data = event.data.json(); } catch { return; }
  const clients = await self.clients.matchAll({type:"window",includeUncontrolled:true});
  if (!data.important && clients.some(client => client.focused && new URL(client.url).pathname === "/app")) return;
  const bot = /^[a-zA-Z0-9_-]{1,64}$/.test(data.bot || "") ? data.bot : "";
  await self.registration.showNotification("ZevBot", {body: data.important ? "Your agent needs your input." : "Your agent has replied.",icon:"/icon-192.png",badge:"/icon-192.png",tag:`zev-${bot || "test"}`,renotify:true,silent:false,data:{url:`/app${bot ? `#bot=${encodeURIComponent(bot)}` : ""}`}});
})()));
self.addEventListener("notificationclick", event => {
  event.notification.close();
  event.waitUntil((async () => {
    const url = new URL(event.notification.data?.url || "/app",self.location.origin);
    if(url.origin !== self.location.origin) return;
    const bot = new URLSearchParams(url.hash.slice(1)).get("bot") || "";
    const clients=await self.clients.matchAll({type:"window",includeUncontrolled:true});
    const app=clients.find(client=>new URL(client.url).pathname==="/app");
    if(!app){await self.clients.openWindow(url.href);return;}
    await app.focus().catch(()=>{});
    // An open page fetches the chat fresh itself; a page that does not answer (old code, frozen)
    // is reloaded instead, so the tap never lands on a stale chat.
    if(await asked(app,{type:"zev-open",bot}))return;
    await app.navigate(url.href).catch(()=>self.clients.openWindow(url.href));
  })());
});
function asked(client,message){
  return new Promise(resolve=>{
    const channel=new MessageChannel();
    const timer=setTimeout(()=>resolve(false),1500);
    channel.port1.onmessage=()=>{clearTimeout(timer);resolve(true);};
    try{client.postMessage(message,[channel.port2]);}catch{clearTimeout(timer);resolve(false);}
  });
}
