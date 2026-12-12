# 把 Squaremap 玩家位置同步到 TeamViewRelay

如果服务器已有可供团队使用的 Squaremap 玩家列表，可以运行一份这个服务，把列表里的位置带进指定房间。玩家既能在[游戏里](https://github.com/MC-TeamViewer/Minecraft_TeamViewer)看，也能在[网页地图](https://github.com/MC-TeamViewer/Minecraft-TeamViewer-Web-Script)看。

**只想在浏览器里看队友？** 安装网页脚本即可。这里的服务负责读取地图数据并转发，交给有权使用和分享这些数据的人运行。

## 开始前

准备 Docker Compose、一个[共享服务](https://github.com/MC-TeamViewer/Minecraft-TeamViewer-Backend)地址、房间号，以及地图运营方提供的 `players.json` 地址。它应返回玩家数据，不是地图首页。

```bash
git clone --recurse-submodules https://github.com/MC-TeamViewer/TeamViewRelay-Squaremap-Source-Client.git
cd TeamViewRelay-Squaremap-Source-Client
cp -n config.example.toml config.toml
```

## 直接读取玩家列表

打开 `config.toml`，替换以下三项。示例里还有一个 `relationships_url`，没有居民目录时请注释掉这一行，避免请求示例域名。

```toml
relay_url = "wss://relay.example.com"
room_code = "your-room"
source_url = "https://map.example.com/tiles/players.json"
```

- `relay_url` 是接收位置的后端，只支持 `ws://` 和 `wss://`。旧后端需要 `/mc-client`。如果服务就在 Docker 宿主机，可填 `ws://host.docker.internal:8765/`，前提是后端允许容器访问。容器里的 `127.0.0.1` 指向容器自身。
- `room_code` 决定谁能在房间里看到这些位置。请先在测试房间确认结果。同一个来源只运行一个实例。
- `source_url` 是提供位置的地图数据地址。只接入允许自动读取和转发的来源。

```bash
docker compose up -d --build
docker compose logs -f squaremap-source
```

看到 `Relay connected` 后，核对日志中的房间号，在同一房间的地图上找一个已知在线的玩家。按 `Ctrl+C` 只退出日志查看；要停止同步，执行 `docker compose down`。

## 已连接，为什么看不到玩家？

- **日志出现 `Squaremap upstream poll failed`**：后端连接正常，但地图数据没有读到。确认数据地址返回 JSON。遇到 `captcha_required` 时，请向站点运营方申请允许自动读取的接口。
- **日志出现 `Relationship upstream poll failed`**：检查或注释掉 `relationships_url`。居民目录和位置列表分开更新，目录故障不会停止位置同步。
- **只有离线位置缺失**：检查客户端是否开启历史位置显示，以及后端是否支持该功能。历史标记不是实时位置。

## 历史位置与居民目录

默认保留 90 天离线记录。Docker 卷 `squaremap-history` 包含玩家身份和坐标，切换房间或数据源前请使用独立的历史文件或卷。`docker compose down` 保留数据，**`down -v` 会删除卷**。

需要显示居民归属、城镇或国家关系时，再配置[示例文件](config.example.toml)里的 `relationships_url` 等字段。`realm_id` 默认取房间号，两者必须相同。目录中的离线居民不会计入实时在线人数。协议 `0.9.1` 起，来自地图或目录的 UUID 会标注为外部来源。

<details>
<summary>其他部署方式：运营方授权的浏览器数据源</summary>

对于需要浏览器渲染的自有或获授权地图，可使用 [browser 配置](config.pass-cdn.example.toml)和 [Compose 配置](compose.yml)。先备份现有配置并停止直连实例。

- 将浏览器模板另存为 `config.toml`，设置后端、房间和独立的 `source_id`。同样检查可选的 `relationships_url`。
- 保留 `source_url = "http://pass-cdn:8080/tiles/players.json"`，将 `PASS_CDN_TARGET_URL` 环境变量设为获授权的实际地图数据地址。前者是容器间地址，后者才是地图地址。

```bash
docker compose --profile browser up -d --build
docker compose --profile browser ps
docker compose --profile browser logs -f pass-cdn squaremap-source
```

确认 `pass-cdn` 显示 `healthy` 且日志有 `players.json updated`，再检查房间中的位置。停止时执行 `docker compose --profile browser down`。构建镜像来源可通过 `RUST_IMAGE` 和 `DEBIAN_IMAGE` 设置。

</details>
