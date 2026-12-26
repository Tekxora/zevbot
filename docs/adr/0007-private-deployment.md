# 0007: Private deployment

Treat every route that exposes personal data, agent execution, settings, files or a desktop stream as private. The HTTPS reverse proxy requires owner authentication before forwarding requests. The application also requires authentication; its port and desktop ports bind to loopback only. Rate-limit failed authentication without throttling authenticated chat streams.

Return no-store and noindex headers. Publish a disallow-all robots file and an empty sitemap without requiring authentication, so compliant crawlers can read them. These are indexing requests, not access controls: authentication is what prevents unauthenticated visitors and crawlers from reading private content. They cannot guarantee that a third party never mentions a domain.

Run the service as a dedicated, unprivileged account. Keep deployment credentials in a root-owned environment file outside the repository. Restrict writable service paths and make other hosted accounts inaccessible to the service. Keep browser profiles in the private application data directory. Do not expose raw desktop ports publicly.

This deployment boundary protects other hosted accounts and public access. It does not isolate the agent from its own browser or grant safe password autofill. The limits and broker requirements in decision 0005 still apply.
