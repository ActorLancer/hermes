apisix:
  node_listen: 9080
  enable_ipv6: false

deployment:
  role: traditional

  role_traditional:
    config_provider: etcd

  etcd:
    host:
      - "http://etcd:2379"
    prefix: "/apisix"
    timeout: 30

  admin:
    admin_listen:
      ip: "0.0.0.0"
      port: 9180

    allow_admin:
      - 0.0.0.0/0

    admin_key:
      - name: "admin"
        key: "__GATEWAY_APISIX_ADMIN_KEY__"
        role: admin
