# Development control image; scripts/k3s-control-dev.sh images builds the
# current locked Cargo sources and supplies stripped binaries + kubectl.
# The context contains no repository state, resource credentials or kubeconfig.
FROM debian:trixie-slim
COPY ca-certificates.crt /etc/ssl/certs/ca-certificates.crt
COPY valled vroster kubectl nats /usr/local/bin/
RUN valled --version && vroster --help >/dev/null && kubectl version --client
ENV HOME=/tmp
USER 10001:10001
ENTRYPOINT ["valled"]
CMD ["run"]
