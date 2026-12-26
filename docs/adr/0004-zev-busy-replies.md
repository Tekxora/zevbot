# 0004: ZevBot and busy-prompt replies

The product name is ZevBot, superseding the name decision in ADR 0002.

Each bot keeps its existing execution queue. While it works, a separate read-only reply can answer questions or search the web. Confirmed work joins the existing queue. The reply model receives limited chat context and cannot access the active worker session. The server answers status requests from live state.
