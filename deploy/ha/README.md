# Refract 两机主备验证

验证环境中，日本是首选主站，芝加哥同时运行 PostgreSQL 备库和 pg_auto_failover 监控库。两台数据库使用 PostgreSQL 18，通过 WireGuard 传输 WAL。

这个监控器布局只用于验证数据库接管和回切。日本同时失去监控库和备库时会在隔离超时后停止写入。生产若要在芝加哥整机离线时仍由日本对外服务，写入权协调须独立于芝加哥。

## 使用隔离数据验证

```sh
docker build -t refract-ha-validation:pg18 deploy/ha
sh deploy/ha/validate.sh
docker image rm refract-ha-validation:pg18
```

脚本在独立 Docker 网络内启动三个临时数据库容器。验证日本停止后芝加哥自动晋升、日本重新加入、切回日本，以及两次写入仍可查询。脚本自动清理容器和网络。脚本中的 `trust` 只用于隔离验证。

## 本地节点控制协议

设置 `REFRACT_HA_CONTROL_DIR` 后，应用仅在该目录中的授权未过期、主域名由本站承接、本站持有写入权时接收业务请求。通过容器单独挂载该目录并限制访问权限，避免复制到另一节点。管理员的「允许无备站运行」保存到同一目录内的 `settings.json`。

协调程序须原子更新 `authority.json`。字段为 ISO 8601 时间 `expires_at`，布尔值 `origin_local`、`can_write`、`standby_available`，以及可选的 UUID `resumed_request_id`。缺失、无效或过期的授权会暂停服务。 `can_write` 需要代表协调程序确认的独占写入权，公开 DNS 查询不能作为该字段的依据。

管理员发起恢复时，应用写入 `resume-request.json`，包含 UUID `id` 和 5 分钟后的 `expires_at`。仅创建恢复请求不会让节点开放业务。线上接管后，原日本主库须重新加入当前主库并追平，才可由管理员安排回切。

## Cloudflare 独立心跳

`witness.mjs` 部署为 Cloudflare Worker，绑定 SQLite Durable Object `Witness` 为 `WITNESS`。为 `JAPAN_KEY` 和 `CHICAGO_KEY` 分别设置独立的密钥。日本向 `/japan` 上报，芝加哥向 `/chicago` 上报。两个入口都要求对应的 Bearer 密钥。Worker 用自身时钟记录收报时间，45 秒没有新报告即标记为过期。距离日本最后一次心跳满 5 分钟时才标记接管等待期已满。日本恢复上报会重置等待期，曾经未收到过日本心跳的实例不会标记等待期已满。使用任一节点凭据发出 GET 可查看两地状态。

在每个节点将 `heartbeat.py` 放到 `/data/refract/ha-witness/`，将该节点的密钥存为同目录下的 `key`，并配置 `config.json` 的 `endpoint` 指向对应的 HTTPS 上报地址。目录权限为 `700`，密钥权限为 `600`。安装随附的 systemd 单元后，运行 `systemctl enable --now refract-ha-heartbeat.timer`，用 `systemctl status refract-ha-heartbeat.timer` 和 `journalctl -u refract-ha-heartbeat.service` 检查运行情况。

心跳记录数据库角色、复制连接和本机就绪状态。

## 租约和接管

启用 `HA_ARMED=1` 后，改用 `refract-ha-lease.timer` 上报，两种上报定时器只运行一个。两地 Docker 容器 `refract` 和 `refract-db` 的实时重启策略和 Compose 配置均须设为 `no`。写入节点只通过有租约的服务启动，具备 `standby.signal` 的只读备库可以直接启动。两地均启用 `refract-ha-fence.timer`，它在本机租约到期后撤掉应用授权并关闭应用和可写数据库的 cgroup。systemd、Docker 和 cgroup v2 是这套隔离的运行前提。隔离机制由客体系统执行，机房控制面的硬隔离另行配置。

Cloudflare 租约为 75 秒，本地租约按发出请求时的 Linux 启动时钟最多计 48 秒。日本失联不到五分钟、芝加哥近期没有持续复制，或者日本从未报告过隔离已生效时，芝加哥不会提升。芝加哥取得租约后提升本地 PostgreSQL，重新加载 Refract 状态，检查 PostgreSQL 和 Redis。随后调用 Cloudflare 修改指定的 `sub.mcii.cc` A 记录。应用收到新入口归属后才开放业务。`DNS_TOKEN`、`DNS_ZONE`、`DNS_RECORD`、`JAPAN_IP` 和 `CHICAGO_IP` 为 Worker 绑定，DNS 令牌仅保存在密钥绑定中。

`managed.json` 用于启动本地隔离，内容为 `node`（`japan` 或 `chicago`）和 `standby_signal`（对应主机上 PostgreSQL `standby.signal` 的绝对路径）。安装时须先在 Cloudflare 验证当前 Japan 租约，并确认本地新租约已写入 `/run/refract-ha/lease`，再放置 `managed.json`。选择自动接管后，租约服务失联足够久也会暂停写入。现用 PostgreSQL 异步复制，故障时未传输的事务可能丢失。部署期间保持租约服务运行，应用停止期间仍会收到节点心跳。

## 生产接入条件

- 使用独立的 Refract 数据库实例和私网地址。从现有实例迁移 Refract 库，保留现有实例上的其他库。
- Refract 进程、支付监听和对账只在当前主库一侧运行。备用入口保持关闭。站点切换时，让 Refract 在新主库重新加载状态。
- 通过 `/readyz` 检查本地数据库是否可写以及 Redis 是否可用。入口仍需检查当前站点已启用。就绪探测只决定流量去向。
- Refract 更新期间保留数据库角色和租约代理，避免应用重启触发交接。
- 自动接管从日本到芝加哥。发生接管后，将日本从当前主库重新建为备库，再安排回切。不要直接启动旧的日本可写库或仅靠修改 DNS 回切。
- `REFRACT_NODE_NAME` 分别设为 `日本橙子` 和 `美国芝加哥`。这个名称由本机配置提供，显示在管理员系统设置。
