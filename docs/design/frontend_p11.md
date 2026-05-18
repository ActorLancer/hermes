# Phase 11：前端完整接入技术设计与实施方案

## 1. 阶段目标

Phase 11 要完成整个数据交易平台的前端闭环：

```text id="59bbrt"
游客浏览市场
→ 注册 / 登录
→ 搜索数据产品
→ 查看产品详情、质量画像、链上证明
→ 选择销售方案
→ 创建订单
→ 支付宝沙箱支付
→ 支付成功
→ 查看 License / Access Grant
→ 下载文件 / 创建 API Key / 调用 API
→ 查看用量、交付日志、链上证明
```

卖家侧：

```text id="7nc8or"
登录
→ 上传数据资产
→ 查看质量画像
→ 提交审核
→ 审核通过
→ 创建 Listing / Sales Plan
→ 上架市场
→ 查看订单、交付、用量、市场指标、链上证明
```

管理员侧：

```text id="g8hncz"
登录
→ 审核资产
→ 管理 Catalog / Listing
→ 查看订单、支付、授权、交付、审计
→ 查看链上 Anchor 任务
→ 查看 DLQ / Worker 状态
→ 处理异常与纠纷
```

---

# 2. 推荐前端技术栈

推荐采用：

```text id="82k4g7"
Next.js App Router
React
TypeScript
Tailwind CSS
shadcn/ui
TanStack Query
openapi-typescript + openapi-fetch
React Hook Form
Zod
Playwright
MSW
```

Next.js App Router 是文件系统路由，支持 React Server Components、Suspense、Server Functions 等能力，适合作为你的前台市场 + 多角色后台的统一前端框架。Next.js 官方认证指南也把认证拆成身份验证、会话管理、授权三个概念，正好对应你已有的 auth / authz 后端能力。([Next.js][1])

TanStack Query 负责服务端状态缓存、查询、mutation 后失效刷新；官方文档建议在 mutation 成功后 invalidate 相关 query，这非常适合订单创建、资产提交审核、Listing 更新、支付状态刷新、下载 token 创建等场景。([TanStack][2])

API 类型建议通过 `openapi-typescript` / `openapi-fetch` 从后端 OpenAPI 自动生成，`openapi-fetch` 官方定位是基于 OpenAPI schema 的类型安全 fetch client，体积小、运行时很轻，适合你这个后端 API 很多、DTO 很复杂的项目。([OpenAPI TypeScript][3])

UI 组件建议用 shadcn/ui，因为它不是黑盒组件库，而是可复制、可定制、可扩展的组件基础；官方文档也强调它是一套可以构建自己设计系统的组件集合。表单校验使用 Zod + React Hook Form，Zod 是 TypeScript-first schema validation library，React Hook Form 提供 TypeScript 支持和大型表单能力。([Shadcn UI][4])

测试建议用 Playwright + MSW。Playwright 官方定位是现代 Web 应用 E2E 测试框架，支持 Chromium、WebKit、Firefox；MSW 可以在浏览器和 Node.js 中拦截请求并返回 mock 响应，适合前端独立开发、组件测试和 E2E 前置 mock。([Playwright][5])

---

# 3. 前端工程目录结构

建议采用 feature-based 结构，而不是按组件类型随意堆叠。

```text id="d9xzhn"
frontend/
├── package.json
├── next.config.ts
├── tsconfig.json
├── tailwind.config.ts
├── components.json
├── playwright.config.ts
├── src/
│   ├── app/
│   │   ├── layout.tsx
│   │   ├── page.tsx
│   │   ├── globals.css
│   │   ├── not-found.tsx
│   │   ├── error.tsx
│   │   ├── loading.tsx
│   │   │
│   │   ├── auth/
│   │   │   ├── login/page.tsx
│   │   │   ├── register/page.tsx
│   │   │   ├── forgot-password/page.tsx
│   │   │   └── reset-password/page.tsx
│   │   │
│   │   ├── marketplace/
│   │   │   ├── page.tsx
│   │   │   ├── [slug]/page.tsx
│   │   │   ├── categories/[slug]/page.tsx
│   │   │   └── sellers/[slug]/page.tsx
│   │   │
│   │   ├── buyer/
│   │   │   ├── layout.tsx
│   │   │   ├── page.tsx
│   │   │   ├── orders/page.tsx
│   │   │   ├── payments/page.tsx
│   │   │   ├── licenses/page.tsx
│   │   │   ├── grants/page.tsx
│   │   │   ├── downloads/page.tsx
│   │   │   ├── api-keys/page.tsx
│   │   │   ├── usage/page.tsx
│   │   │   └── proofs/page.tsx
│   │   │
│   │   ├── seller/
│   │   │   ├── layout.tsx
│   │   │   ├── page.tsx
│   │   │   ├── assets/page.tsx
│   │   │   ├── assets/new/page.tsx
│   │   │   ├── assets/[assetId]/page.tsx
│   │   │   ├── listings/page.tsx
│   │   │   ├── listings/[listingId]/page.tsx
│   │   │   ├── sales-plans/page.tsx
│   │   │   ├── provider-connections/page.tsx
│   │   │   ├── marketplace/page.tsx
│   │   │   ├── orders/page.tsx
│   │   │   ├── delivery/page.tsx
│   │   │   └── proofs/page.tsx
│   │   │
│   │   ├── admin/
│   │   │   ├── layout.tsx
│   │   │   ├── page.tsx
│   │   │   ├── reviews/page.tsx
│   │   │   ├── users/page.tsx
│   │   │   ├── assets/page.tsx
│   │   │   ├── catalog/page.tsx
│   │   │   ├── orders/page.tsx
│   │   │   ├── payments/page.tsx
│   │   │   ├── licenses/page.tsx
│   │   │   ├── delivery/page.tsx
│   │   │   ├── chain/page.tsx
│   │   │   ├── audit/page.tsx
│   │   │   └── system/page.tsx
│   │   │
│   │   └── payment/
│   │       ├── return/page.tsx
│   │       ├── success/page.tsx
│   │       └── failed/page.tsx
│   │
│   ├── features/
│   │   ├── auth/
│   │   ├── catalog/
│   │   ├── buyer/
│   │   ├── seller/
│   │   ├── admin/
│   │   ├── assets/
│   │   ├── quality/
│   │   ├── listings/
│   │   ├── orders/
│   │   ├── payments/
│   │   ├── access/
│   │   ├── delivery/
│   │   ├── chain/
│   │   └── audit/
│   │
│   ├── shared/
│   │   ├── api/
│   │   ├── auth/
│   │   ├── config/
│   │   ├── hooks/
│   │   ├── layouts/
│   │   ├── lib/
│   │   ├── stores/
│   │   ├── types/
│   │   └── ui/
│   │
│   ├── generated/
│   │   └── api/
│   │       ├── schema.d.ts
│   │       └── client.ts
│   │
│   ├── mocks/
│   │   ├── browser.ts
│   │   ├── server.ts
│   │   └── handlers/
│   │
│   └── tests/
│       ├── e2e/
│       ├── integration/
│       └── fixtures/
```

---

# 4. 路由设计

## 4.1 公开路由

```text id="k4xq3i"
/
首页

/marketplace
公开市场搜索列表

/marketplace/[slug]
数据产品详情页

/marketplace/categories/[slug]
分类页

/marketplace/sellers/[slug]
卖家公开主页

/auth/login
登录

/auth/register
注册

/auth/forgot-password
忘记密码

/auth/reset-password
重置密码

/payment/return
支付宝沙箱返回页

/payment/success
支付成功页

/payment/failed
支付失败页
```

公开路由允许未登录访问，但购买、收藏、下单、下载、API Key 等操作需要登录。

---

## 4.2 买家路由

```text id="uosxmu"
/buyer
买家概览

/buyer/orders
我的订单

/buyer/payments
我的支付

/buyer/licenses
我的 License

/buyer/grants
我的 Access Grant

/buyer/downloads
文件下载 / 下载记录

/buyer/api-keys
API Key 管理

/buyer/usage
API 调用用量

/buyer/proofs
我的链上证明
```

---

## 4.3 卖家路由

```text id="mct4u7"
/seller
卖家概览

/seller/assets
数据资产管理

/seller/assets/new
上传数据资产

/seller/assets/[assetId]
资产详情、版本、质量画像、审核状态

/seller/listings
Listing 管理

/seller/listings/[listingId]
Listing 详情

/seller/sales-plans
销售方案管理

/seller/provider-connections
Proxy API Provider 接入管理

/seller/marketplace
市场展示状态与指标

/seller/orders
卖家订单

/seller/delivery
交付统计

/seller/proofs
资产链上证明
```

---

## 4.4 管理员路由

```text id="ptcuew"
/admin
管理员概览

/admin/reviews
审核中心

/admin/users
用户管理

/admin/assets
资产管理

/admin/catalog
Catalog / Marketplace 管理

/admin/orders
订单管理

/admin/payments
支付管理

/admin/licenses
License / Access Grant 管理

/admin/delivery
交付与调用监控

/admin/chain
链上 Anchor / Contract Automation

/admin/audit
审计日志

/admin/system
Worker / DLQ / Outbox / 系统任务
```

---

# 5. API 接入设计

## 5.1 OpenAPI 类型生成

后端已经有 OpenAPI 的情况下，前端必须从后端 OpenAPI 生成类型，避免手写 DTO 漂移。

建议脚本：

```json id="x720xv"
{
  "scripts": {
    "api:gen": "openapi-typescript ../backend/openapi.json -o src/generated/api/schema.d.ts",
    "api:check": "pnpm api:gen && tsc --noEmit",
    "test:e2e": "playwright test",
    "test:e2e:ui": "playwright test --ui"
  }
}
```

API client：

```ts id="6cyu33"
import createClient from "openapi-fetch";
import type { paths } from "@/generated/api/schema";

export const apiClient = createClient<paths>({
  baseUrl: process.env.NEXT_PUBLIC_API_BASE_URL,
  credentials: "include",
});
```

如果后端使用 Bearer access token：

```ts id="54bs3v"
apiClient.use({
  async onRequest({ request }) {
    const token = authTokenStore.getAccessToken();

    if (token) {
      request.headers.set("Authorization", `Bearer ${token}`);
    }

    request.headers.set("X-Client", "hermes-web");
    return request;
  },
});
```

---

## 5.2 API 分层

不要在页面里直接写 `apiClient.GET(...)`。建议每个 feature 有自己的 API module：

```text id="hfw34e"
features/catalog/api.ts
features/auth/api.ts
features/orders/api.ts
features/assets/api.ts
features/delivery/api.ts
features/chain/api.ts
```

示例：

```ts id="ildtae"
export async function searchCatalogProducts(params: CatalogSearchParams) {
  const { data, error } = await apiClient.GET("/v1/public/catalog/products", {
    params: {
      query: params,
    },
  });

  if (error) {
    throw normalizeApiError(error);
  }

  return data;
}
```

---

## 5.3 Query Key 规范

统一 query keys：

```ts id="hxm9go"
export const queryKeys = {
  auth: {
    me: ["auth", "me"] as const,
  },
  catalog: {
    list: (params: CatalogSearchParams) => ["catalog", "products", params] as const,
    detail: (slug: string) => ["catalog", "product", slug] as const,
    categories: ["catalog", "categories"] as const,
    tags: (type?: string) => ["catalog", "tags", type] as const,
    seller: (slug: string) => ["catalog", "seller", slug] as const,
  },
  buyer: {
    orders: (params?: unknown) => ["buyer", "orders", params] as const,
    licenses: ["buyer", "licenses"] as const,
    grants: ["buyer", "grants"] as const,
    downloads: ["buyer", "downloads"] as const,
    apiKeys: ["buyer", "apiKeys"] as const,
    usage: ["buyer", "usage"] as const,
  },
  seller: {
    assets: ["seller", "assets"] as const,
    listings: ["seller", "listings"] as const,
    marketplace: ["seller", "marketplace"] as const,
  },
  admin: {
    reviews: ["admin", "reviews"] as const,
    catalog: ["admin", "catalog"] as const,
    chain: ["admin", "chain"] as const,
    audit: ["admin", "audit"] as const,
  },
};
```

---

## 5.4 Mutation 后缓存失效规则

典型规则：

```text id="3e05dp"
登录成功
→ invalidate auth.me

上传资产成功
→ invalidate seller.assets

提交审核成功
→ invalidate seller.assets / asset.detail

审核通过
→ invalidate admin.reviews / seller.assets / catalog.list

创建 Listing
→ invalidate seller.listings / catalog.list

创建 Sales Plan
→ invalidate seller.listings / catalog.detail

创建订单
→ invalidate buyer.orders

支付成功
→ invalidate buyer.orders / buyer.licenses / buyer.grants

创建 Download Token
→ invalidate buyer.downloads

创建 API Key
→ invalidate buyer.apiKeys

撤销 API Key
→ invalidate buyer.apiKeys

链上证明完成
→ invalidate catalog.detail / chain.proofs
```

---

# 6. 认证与会话设计

## 6.1 Token 存储建议

推荐优先使用：

```text id="ah1876"
HttpOnly Secure SameSite Cookie 保存 refresh/session
短期 access token 保存在内存或通过 /me 接口恢复
```

如果后端当前已经使用 Bearer token + Redis session，也可以先按现有后端实现接入，但前端不要把 refresh token 放 localStorage。

## 6.2 Auth Provider

```tsx id="lt8iwc"
<AuthProvider>
  <QueryClientProvider>
    <AppShell>{children}</AppShell>
  </QueryClientProvider>
</AuthProvider>
```

Auth state：

```ts id="duy68l"
type AuthState = {
  user: CurrentUser | null;
  roles: Array<"buyer" | "seller" | "admin">;
  isAuthenticated: boolean;
  isLoading: boolean;
};
```

## 6.3 角色守卫

```tsx id="snlox6"
export function RoleGuard({
  allow,
  children,
}: {
  allow: Array<"buyer" | "seller" | "admin">;
  children: React.ReactNode;
}) {
  const { user, isLoading } = useAuth();

  if (isLoading) return <PageLoading />;

  if (!user) {
    redirect("/auth/login");
  }

  if (!allow.some((role) => user.roles.includes(role))) {
    return <ForbiddenPage />;
  }

  return <>{children}</>;
}
```

## 6.4 路由保护

```text id="pedelu"
buyer/* 需要 buyer 或 admin
seller/* 需要 seller 或 admin
admin/* 只允许 admin
marketplace/* 公开
purchase-intent 需要 buyer
```

---

# 7. 状态管理设计

## 7.1 状态分类

```text id="l8u5vb"
服务端状态：
TanStack Query

表单状态：
React Hook Form + Zod

轻量全局 UI 状态：
Zustand 或 React Context

URL 状态：
searchParams

本地临时状态：
useState/useReducer
```

## 7.2 不建议 Redux

当前项目更适合：

```text id="zibgu4"
TanStack Query 管服务端数据
Zustand 管 UI 偏好和轻量状态
React Hook Form 管表单
```

不需要为所有内容引入 Redux，避免重复缓存后端状态。

## 7.3 URL 状态

市场搜索页必须把筛选条件放 URL：

```text id="f8zvqx"
/marketplace?q=weather&delivery_mode=api_hosted&quality_min=80&sort=trust_desc&page=1
```

原因：

```text id="zg5yxs"
可分享
可刷新恢复
可浏览器前进后退
可 SEO 友好
```

---

# 8. 页面设计

## 8.1 首页 `/`

模块：

```text id="edj2ew"
顶部导航
搜索入口
平台能力介绍
热门数据产品
高质量数据产品
链上存证数据产品
交付方式介绍
卖家入驻入口
页脚
```

组件：

```text id="solrdl"
HeroSearch
FeaturedProductGrid
TrustProofSection
DeliveryModesSection
SellerCTA
```

---

## 8.2 市场列表页 `/marketplace`

功能：

```text id="hwyksv"
关键词搜索
分类筛选
标签筛选
价格筛选
交付方式筛选
质量评分筛选
链上存证筛选
排序
分页
产品卡片
空状态
加载骨架屏
```

组件：

```text id="h0vsmd"
CatalogSearchBar
CatalogFilterSidebar
CatalogSortSelect
CatalogProductGrid
CatalogProductCard
CatalogFacetPanel
CatalogPagination
```

---

## 8.3 商品详情页 `/marketplace/[slug]`

模块：

```text id="miff5z"
产品标题与摘要
卖家信息
质量画像摘要
字段预览
链上证明
销售方案
交付方式
购买按钮
样例/脱敏预览
常见问题
```

组件：

```text id="arct17"
ProductHero
QualitySummaryCard
DatasetFieldPreviewTable
ChainProofPanel
SalesPlanSelector
PurchasePanel
DeliveryModeExplainer
SellerProfileCard
```

购买流程：

```text id="qnkztc"
选择 Sales Plan
→ POST purchase-intent
→ 如果未登录，跳转 login?next=current
→ 如果可购买，跳转订单创建 / 支付流程
```

---

## 8.4 买家后台

### `/buyer`

```text id="db7cif"
订单数量
可用 License
可用 Access Grant
下载次数
API 调用次数
最近购买
最近交付
异常提醒
```

### `/buyer/orders`

```text id="0xmopj"
订单列表
订单状态
支付状态
订单详情
继续支付
取消订单
查看授权
```

### `/buyer/licenses`

```text id="kwq9bh"
License 列表
状态
有效期
关联产品
链上证明
```

### `/buyer/grants`

```text id="x36u5j"
Access Grant 列表
交付方式
额度剩余
有效期
下载/API 入口
```

### `/buyer/downloads`

```text id="1ryxha"
可下载文件列表
生成 Download Token
下载按钮
下载记录
失败原因
```

### `/buyer/api-keys`

```text id="7m1qpv"
API Key 列表
创建 API Key
撤销 API Key
显示一次性明文 key
调用示例
```

### `/buyer/usage`

```text id="x69y9i"
API 调用日志
下载日志
用量图表
quota 剩余
```

### `/buyer/proofs`

```text id="syq1dy"
License 证明
Access Grant 证明
下载证明
API usage Merkle proof
```

---

## 8.5 卖家后台

### `/seller/assets`

```text id="a1rdne"
资产列表
状态
审核状态
质量评分
版本数
是否上架
```

### `/seller/assets/new`

上传流程建议做成 Stepper：

```text id="ksb186"
Step 1：基础信息
Step 2：上传文件
Step 3：字段映射 / 数据说明
Step 4：提交质量分析
Step 5：确认并提交审核
```

### `/seller/assets/[assetId]`

```text id="x7sycb"
资产详情
版本列表
文件列表
质量画像
脱敏预览
审核记录
链上证明
提交审核按钮
```

### `/seller/listings`

```text id="c7r437"
Listing 列表
上架状态
关联资产
销售方案数量
市场状态
```

### `/seller/sales-plans`

```text id="y0fb0h"
销售方案列表
创建销售方案
价格
授权周期
交付方式
下载次数/API 次数
```

### `/seller/provider-connections`

```text id="drbybn"
Proxy API Provider 连接
Hosted API endpoint
连接测试
endpoint schema
审核状态
```

### `/seller/marketplace`

```text id="dz8f82"
商品公开状态
搜索曝光
点击
订单
成交
质量评分
链上证明覆盖率
```

---

## 8.6 管理员后台

### `/admin/reviews`

```text id="boon08"
待审核资产
质量报告
字段预览
卖家信息
审核通过 / 驳回
审核意见
```

### `/admin/catalog`

```text id="92wqfe"
市场商品列表
隐藏 / 恢复
分类 / 标签
推荐位
索引任务
```

### `/admin/chain`

```text id="vdd7aa"
链上 Anchor 列表
交易状态
合约部署
Merkle batch
失败重试
Contract Automation Action
```

### `/admin/system`

```text id="62jnxx"
outbox 状态
worker 状态
DLQ
NATS consumer lag
Redis 状态
PostgreSQL 任务
```

---

# 9. 组件设计

## 9.1 基础 Layout

```text id="in5jck"
PublicLayout
DashboardLayout
BuyerLayout
SellerLayout
AdminLayout
AuthLayout
```

DashboardLayout：

```text id="w9cdgt"
Sidebar
Topbar
Breadcrumb
UserMenu
RoleSwitcher
NotificationBell
ContentContainer
```

---

## 9.2 通用组件

```text id="nax9rh"
DataTable
StatusBadge
RoleBadge
MoneyText
DateTimeText
CopyButton
JsonViewer
EmptyState
ErrorState
PageHeader
PageLoading
ConfirmDialog
FormSection
MetricCard
StepIndicator
FileUploadDropzone
```

---

## 9.3 业务组件

Catalog：

```text id="ivfru7"
ProductCard
ProductGrid
CatalogFilterSidebar
QualityBadge
ChainProofBadge
DeliveryModeBadge
SalesPlanCard
PurchasePanel
SellerProfileCard
```

Assets：

```text id="krff9l"
AssetStatusBadge
AssetUploadWizard
AssetVersionTable
QualityProfilePanel
DatasetFieldTable
ReviewTimeline
```

Orders / Payments：

```text id="7m5hc1"
OrderStatusBadge
PaymentStatusBadge
OrderTimeline
PaymentActionPanel
AlipaySandboxPanel
```

Access / Delivery：

```text id="3goz0s"
LicenseCard
AccessGrantCard
QuotaProgress
DownloadTokenDialog
DownloadLogTable
ApiKeyCreateDialog
ApiKeyRevealDialog
ApiUsageTable
```

Chain：

```text id="tqt9tu"
ChainProofCard
TxHashLink
MerkleProofViewer
AnchorStatusBadge
ContractEventTable
```

Admin：

```text id="v6y5eh"
ReviewDecisionDialog
CatalogCurationEditor
DLQMessageTable
AuditLogTable
WorkerStatusCard
```

---

# 10. 表单设计

所有表单使用：

```text id="grm3vg"
React Hook Form + Zod Resolver
```

示例：

```ts id="4kiglh"
const createSalesPlanSchema = z.object({
  name: z.string().min(2).max(80),
  deliveryMode: z.enum(["file_download", "api_hosted", "api_proxy"]),
  priceCents: z.number().int().positive(),
  currency: z.literal("CNY"),
  licenseDays: z.number().int().positive(),
  quota: z.object({
    downloadCount: z.number().int().optional(),
    apiCall: z.number().int().optional(),
  }),
});
```

重点表单：

```text id="r50f24"
登录
注册
忘记密码
资产上传
提交审核
创建 Listing
创建 Sales Plan
Provider Connection
创建 API Key
管理员审核
管理员隐藏商品
管理员重试 Chain Job
```

---

# 11. 错误处理设计

## 11.1 统一错误类型

```ts id="b0bpz6"
type ApiError = {
  code: string;
  message: string;
  requestId?: string;
  details?: unknown;
};
```

## 11.2 错误展示规则

```text id="14uiol"
401：跳转登录
403：展示无权限页面
404：展示 not-found
409：展示业务冲突提示
422：表单字段错误
429：展示限流提示
500：展示 request_id，方便排查
```

## 11.3 常见业务错误

```text id="w72eu9"
ASSET_NOT_APPROVED
LISTING_NOT_ONLINE
SALES_PLAN_INACTIVE
ORDER_ALREADY_PAID
PAYMENT_PENDING
LICENSE_EXPIRED
GRANT_REVOKED
QUOTA_EXHAUSTED
DOWNLOAD_TOKEN_EXPIRED
API_KEY_REVOKED
CHAIN_ANCHOR_PENDING
```

---

# 12. 权限设计

## 12.1 前端权限不是安全边界

前端权限只负责体验，真正安全必须由后端 AuthZ 保证。

## 12.2 页面级权限

```ts id="5mk4hu"
const routePermissions = {
  "/buyer": ["buyer", "admin"],
  "/seller": ["seller", "admin"],
  "/admin": ["admin"],
};
```

## 12.3 动作级权限

```ts id="j9pmsd"
type Action =
  | "asset.create"
  | "asset.submit_review"
  | "listing.publish"
  | "sales_plan.create"
  | "order.create"
  | "download.issue_token"
  | "api_key.create"
  | "review.approve"
  | "chain.retry_anchor";
```

按钮根据权限显示：

```tsx id="icwwfc"
<Can action="asset.submit_review" resource={asset}>
  <Button>提交审核</Button>
</Can>
```

注意：即使按钮隐藏，接口仍然必须由后端拒绝非法访问。

---

# 13. 支付流程设计

## 13.1 购买路径

```text id="jszmpr"
Product Detail
→ 选择 Sales Plan
→ purchase-intent
→ create order
→ create payment
→ 跳转支付宝沙箱
→ payment return page
→ 轮询订单 / 支付状态
→ 成功后跳转 buyer/orders/{id} 或 buyer/grants
```

## 13.2 支付返回页

`/payment/return`：

```text id="h5urc8"
读取 order_id / trade_no
调用 payment status API
如果 pending，则轮询
如果 paid，则展示成功
如果 failed，则展示失败
```

轮询策略：

```text id="achr67"
间隔 2s
最多 60s
用户可手动刷新
```

---

# 14. 下载与 API 调用前端设计

## 14.1 下载

流程：

```text id="t5lcka"
买家进入 /buyer/downloads
→ 选择 Access Grant
→ 点击生成下载链接
→ 后端返回一次性 download_token
→ 前端立即触发下载
→ 刷新下载日志
```

注意：

```text id="fer8l3"
download_token 只展示短时间
不要持久化到 localStorage
不要记录到前端日志
```

## 14.2 API Key

流程：

```text id="cjjl28"
买家进入 /buyer/api-keys
→ 选择 Grant
→ 创建 API Key
→ 弹窗显示明文 key
→ 用户复制
→ 关闭后不再展示
```

前端必须提示：

```text id="cj362d"
请立即复制 API Key，关闭后无法再次查看。
```

## 14.3 API 调用示例

为每个 Hosted / Proxy API endpoint 展示：

```text id="xnr7ss"
curl 示例
JavaScript fetch 示例
Python requests 示例
请求参数说明
quota 说明
错误码说明
```

---

# 15. 链上证明前端设计

展示：

```text id="w7kbwf"
链上状态
合约名称
合约地址
tx_hash
block_number
anchored_at
payload_hash
merkle_root
proof
```

TxHash 组件：

```text id="1w0nmh"
本地 Anvil：显示 tx_hash，可复制
测试网 / 主网：链接到 explorer
```

Merkle Proof Viewer：

```text id="9s4ctl"
leaf hash
proof path
root
验证结果
```

---

# 16. 测试方案

## 16.1 单元测试

工具：

```text id="uz0xdo"
Vitest
Testing Library
```

覆盖：

```text id="6mk6eu"
权限工具
query key 工具
API error normalize
money/date format
Zod schema
filter parser
sort parser
URL search params parser
```

---

## 16.2 组件测试

覆盖：

```text id="uk9eh8"
ProductCard
ProductFilters
SalesPlanCard
PurchasePanel
AssetUploadWizard
QualitySummaryCard
ChainProofCard
AccessGrantCard
DownloadTokenDialog
ApiKeyRevealDialog
ReviewDecisionDialog
DataTable
```

使用 MSW mock API 响应。

---

## 16.3 集成测试

覆盖页面级：

```text id="0sqlfr"
市场搜索页搜索和筛选
商品详情页选择销售方案
登录后 purchase intent
买家订单页刷新支付状态
卖家资产上传流程
管理员审核流程
链上 proof 查询
```

---

## 16.4 E2E 测试

使用 Playwright。

核心路径：

```text id="o7jp94"
1. 游客访问首页
2. 游客搜索数据产品
3. 游客查看商品详情
4. 游客点击购买，跳转登录
5. 用户登录
6. 创建订单
7. 进入支付宝沙箱支付
8. 支付返回
9. 买家看到 License / Grant
10. 买家生成下载 token 并下载
11. 买家创建 API Key
12. 买家查看 usage
```

卖家路径：

```text id="n1cyq2"
1. 卖家登录
2. 上传资产
3. 查看质量画像
4. 提交审核
5. 创建 Listing
6. 创建 Sales Plan
7. 上架市场
8. 查看市场指标
```

管理员路径：

```text id="mjrh51"
1. 管理员登录
2. 审核资产
3. 查看 Catalog 商品
4. 查看订单支付
5. 查看 Delivery logs
6. 查看 Chain anchor job
7. 重试失败任务
```

安全路径：

```text id="i9bgbk"
普通用户不能访问 /admin
买家不能访问其他买家的订单
卖家不能访问其他卖家的资产
未登录不能创建订单
未登录不能创建 download token
隐藏商品不能通过 slug 访问
```

---

# 17. Agent 提示词

下面这段可以直接交给开发 Agent。

````markdown id="lajc3x"


````

---

# 最终实施顺序

建议让 Agent 按这个顺序做：

```text id="0sa9f5"
Step 1：前端工程基础、依赖、目录结构
Step 2：OpenAPI 类型生成与 API Client
Step 3：AuthProvider、登录注册、角色守卫
Step 4：Public Marketplace
Step 5：Buyer Dashboard
Step 6：Seller Dashboard
Step 7：Admin Dashboard
Step 8：支付 / 下载 / API Key / 链上证明联调
Step 9：MSW + Unit + Component Tests
Step 10：Playwright E2E
Step 11：UI 细节修复与生产化整理
````

完成 Phase 11 后，你的平台就从“后端能力完整”进入“用户可真实使用”的阶段。

[1]: https://nextjs.org/docs/app?utm_source=chatgpt.com "Next.js Docs: App Router"
[2]: https://tanstack.com/query/v5/docs/framework/react/guides/invalidations-from-mutations?utm_source=chatgpt.com "Invalidations from Mutations | TanStack Query React Docs"
[3]: https://openapi-ts.dev/openapi-fetch/?utm_source=chatgpt.com "openapi-fetch"
[4]: https://ui.shadcn.com/?utm_source=chatgpt.com "The Foundation for your Design System - shadcn/ui"
[5]: https://playwright.dev/docs/intro?utm_source=chatgpt.com "Installation"
