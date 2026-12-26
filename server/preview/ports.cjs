// Prints two free loopback ports: gateway and app. Fresh ports every start, so a stale server
// can never cause EADDRINUSE.
"use strict";
const net = require("node:net");
const take = () => new Promise((resolve) => { const s = net.createServer(); s.listen(0, "127.0.0.1", () => { const { port } = s.address(); s.close(() => resolve(port)); }); });
(async () => console.log(`${await take()} ${await take()}`))();
