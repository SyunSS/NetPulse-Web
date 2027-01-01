<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { useMediaQuery } from '@vueuse/core'
import { AnimatePresence, motion } from 'motion-v'
import { closeGuide, guideState, markGuideSeen, setGuideStep } from '@/utils/guide'
import { resolveMotionElement, springDrawer } from '@/utils/motion'

interface GuideAction {
  label: string
  to: string
  primary?: boolean
}

interface GuidePoint {
  term: string
  text: string
}

interface GuideSection {
  id: string
  index: string
  label: string
  title: string
  lead: string
  points: GuidePoint[]
  actions: GuideAction[]
  tip: string
}

const SECTIONS: GuideSection[] = [
  {
    id: 'start',
    index: '01',
    label: '选类型与模式',
    title: '先决定测什么、测多细',
    lead: '测试类型决定采集方式，测试模式决定采集时间和指标范围。第一次使用建议先用「网页打开 + 快速模式」跑一个公开网址。',
    points: [
      { term: '网页打开', text: '记录页面能否打开、首屏打开耗时，以及域名解析、连接、加密握手、HTTP 请求各段的耗时，适合检查站点可访问性与打开速度。' },
      { term: '视频播放', text: '记录视频能否起播、起播耗时与受限提示。需要登录才能播放的平台可能显示「访问受限」，此时可以改测公开视频。' },
      { term: '文件下载', text: '记录文件能否下载、下载耗时与文件大小，适合检查下载链接是否有效。' },
      { term: '网络连通', text: '记录丢包率与平均往返耗时，适合检查某台主机或地址是否可达。' },
      { term: '快速模式', text: '采集时间较短，只跑基础指标。适合日常巡检、先发现有没有问题。' },
      { term: '完整模式', text: '按完整采集时间跑全部指标。适合复核问题、留存证据和对外汇报。两种模式的结果始终分开统计，不混算。' },
    ],
    actions: [
      { label: '去新建任务', to: '/tasks/new', primary: true },
      { label: '查看已有任务', to: '/tasks' },
    ],
    tip: '目标需要是公开可访问的地址；登录后才能看的内容会被记为「访问受限」。',
  },
  {
    id: 'create',
    index: '02',
    label: '发起测试',
    title: '填好四步，任务就开始跑',
    lead: '在「新建任务」页依次选择类型与模式、填写目标、确认指标、创建任务。创建后会直接进入任务详情，能看到排队与执行进度。',
    points: [
      { term: '目标', text: '每行一个。网页、视频与下载要填带 http:// 或 https:// 的完整网址；网络连通填主机名或 IP 地址。' },
      { term: '导入文件', text: '可以一次选择 .txt（每行一个目标）或 .json（字符串数组）文件，大小上限 512 KiB。导入后仍可继续编辑。' },
      { term: '重复次数', text: '同一个目标生成几个测试项，用于多次采样。同一个目标只写一行，需要多次就调大这个数字。' },
      { term: '最多执行次数', text: '单个测试目标最多执行几次，包含失败后的重试。只测一次就保持 1。达到上限后旧任务不再接受重试，可新建复测任务，原结果会保留。' },
      { term: '采集指标', text: '默认勾选当前模式的全部指标。取消勾选会缩小采集范围，不会改变成功率的统计口径。' },
    ],
    actions: [{ label: '打开新建任务页', to: '/tasks/new', primary: true }],
    tip: '页面会实时校验目标，问题修正后「创建任务」才可点击；创建前会提示将生成多少个测试项。',
  },
  {
    id: 'read',
    index: '03',
    label: '看懂结果',
    title: '先读结论，再看时间轴与明细',
    lead: '回到「质量概览」或任务详情查看结果。概览先给一句结论，再用四类测试共用的时间轴展示每个时段测了多少。',
    points: [
      { term: '结论句', text: '直接说明所选时段有没有打开、起播或下载失败，哪些类型还没有测试记录。' },
      { term: '四类测试同一时段', text: '每个格子是一个时间段，竖条高度表示取得完整结果的比例；点击格子可查看各模式、平台的成功次数、失败次数与原因。' },
      { term: '成功率', text: '成功次数 ÷ 可判断次数。快速与完整模式分别统计；访问受限、采集失败、无数据不计入成功率并单独列出。可判断次数大于 0 时的 0% 是真实结果。' },
      { term: '完整率', text: '取得完整结果的测试项占全部测试项的比例，用来看这次测试覆盖了多少目标。' },
      { term: '需要关注', text: '列出访问受限、采集失败、无数据与数值变化，每条都保留定位入口，可直接打开对应记录。' },
    ],
    actions: [
      { label: '查看质量概览', to: '/', primary: true },
      { label: '打开汇报视图', to: '/report' },
    ],
    tip: '时间轴上的空白表示该时段没有测试记录，既不是失败，也不是 0%。',
  },
  {
    id: 'fix',
    index: '04',
    label: '处理受限与失败',
    title: '先分清「没测成」和「测了但没通过」',
    lead: '结果里的状态含义不同，处理方式也不同。概览和详情里都使用中文状态，鼠标悬停或展开即可看到原因。',
    points: [
      { term: '业务失败', text: '测试正常执行完成，但目标没有达到预期，例如页面打不开、视频不能起播、文件不能下载。' },
      { term: '访问受限', text: '目标要求登录、验证码或平台限制（例如未登录无法播放）。系统不会绕过登录与验证；可以改测公开页面，或由管理员准备视频平台登录环境后再测。' },
      { term: '采集失败', text: '浏览器启动、页面加载或采集过程出错，通常与目标、网络或采集环境有关。可以重试，或先到设置页确认服务状态正常。' },
      { term: '结果不完整 / 无数据', text: '部分指标没有采到或样本不足。在完整率与样本情况里查看缺了什么，不要当作失败处理。' },
      { term: '重试', text: '在任务详情查看每个目标的执行记录；需要时可重新创建任务，或在创建时调高「最多执行次数」。' },
    ],
    actions: [
      { label: '打开任务列表', to: '/tasks', primary: true },
      { label: '查看服务状态', to: '/settings' },
    ],
    tip: '技术细节折叠在错误提示的「技术信息」里，日常汇报不需要展开。',
  },
  {
    id: 'share',
    index: '05',
    label: '导出与汇报',
    title: '把结果带出去',
    lead: '结果可以生成 16:9 汇报页面，也可以导出为文件；需要定期执行时使用测试计划。',
    points: [
      { term: '汇报视图', text: '按当前筛选生成 16:9 汇报页面，支持全屏查看、打印或另存为 PDF；与质量概览使用同一查询和统计口径。' },
      { term: '导出结果', text: '在任务详情或运行结果页选择 xlsx、csv 或 json 后导出，默认 xlsx。导出内容对应当前任务或这次运行的结果。' },
      { term: '测试计划', text: '需要定时或批量执行时，在「测试计划」里配置测试项和调度。启用后按设定时间自动运行，每次运行都有独立记录，可查看、取消和导出；删除计划会同时清除它的历史运行记录及运行产生的任务。' },
      { term: '旧任务', text: '旧记录只读展示，保留旧汇总口径，不参与新的概览统计与导出。' },
    ],
    actions: [
      { label: '打开测试计划', to: '/plans', primary: true },
      { label: '打开汇报视图', to: '/report' },
    ],
    tip: '汇报前先确认时段、模式与筛选条件；汇报视图与质量概览使用同一份数据。',
  },
]

const FAQS: Array<{ question: string; answer: string }> = [
  {
    question: '为什么成功率显示「无数据」或「暂无可判断」？',
    answer: '可判断次数为 0 时无法计算成功率，例如样本全部访问受限或采集失败。这些状态会单独列出，不代表 0%。',
  },
  {
    question: '快速模式与完整模式的结果能合并看吗？',
    answer: '不能合并计算。概览与汇报都按模式分开显示；做前后对比时请使用同一种模式。',
  },
  {
    question: '「访问受限」和「业务失败」有什么区别？',
    answer: '访问受限是没能取得目标内容，例如登录、验证码或平台限制，不计入成功率；业务失败是测试正常执行但目标没有达到预期，计入成功率。',
  },
  {
    question: '为什么时间轴上有空白格？',
    answer: '该时段没有对应类型的测试记录。空白不是失败，也不是 0%。',
  },
  {
    question: '普通用户能修改后端配置吗？',
    answer: '不能。设置页只保存当前浏览器里的主题与时区偏好；视频登录环境等由管理员在部署侧配置。',
  },
  {
    question: '为什么旧任务没有重试记录与完整率？',
    answer: '旧任务来自旧版记录，只保留旧汇总结果，以只读方式展示，不参与新统计与导出。',
  },
]

const panelRef = ref<HTMLElement | null>(null)
function setPanelRef(value: unknown): void {
  panelRef.value = resolveMotionElement(value)
}
const currentIndex = computed(() => {
  const index = SECTIONS.findIndex((section) => section.id === guideState.step)
  return index < 0 ? 0 : index
})
const current = computed(() => SECTIONS[currentIndex.value])
const atFirst = computed(() => currentIndex.value === 0)
const atLast = computed(() => currentIndex.value === SECTIONS.length - 1)
const narrow = useMediaQuery('(max-width: 760px)')
const panelInitial = computed(() =>
  narrow.value ? { opacity: 0, x: 0, y: 48 } : { opacity: 0, x: 56, y: 0 },
)

function goTo(index: number): void {
  const section = SECTIONS[index]
  if (!section) return
  setGuideStep(section.id)
}

function onKeydown(event: KeyboardEvent): void {
  if (event.key === 'Escape' && guideState.open) {
    event.stopPropagation()
    closeGuide()
  }
}

watch(
  () => guideState.open,
  async (open) => {
    if (!open) return
    markGuideSeen()
    await nextTick()
    panelRef.value?.focus()
  },
)

onMounted(() => window.addEventListener('keydown', onKeydown))
onBeforeUnmount(() => window.removeEventListener('keydown', onKeydown))
</script>

<template>
  <Teleport to="body">
    <AnimatePresence :initial="false">
      <motion.aside
        v-if="guideState.open"
        key="guide-panel"
        :ref="setPanelRef"
        class="guide-panel"
        role="region"
        aria-label="使用说明"
        tabindex="-1"
        :initial="panelInitial"
        :animate="{ opacity: 1, x: 0, y: 0 }"
        :exit="panelInitial"
        :transition="springDrawer"
      >
        <header class="guide-head">
          <div>
            <p class="guide-kicker">使用说明</p>
            <h2>从一次测试到一份汇报</h2>
          </div>
          <button class="icon-btn" type="button" aria-label="收起使用说明" @click="closeGuide">
            <svg viewBox="0 0 20 20" aria-hidden="true"><path d="M5 5l10 10M15 5 5 15" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" /></svg>
          </button>
        </header>

        <nav class="guide-steps" aria-label="说明章节">
          <button
            v-for="(section, index) in SECTIONS"
            :key="section.id"
            class="guide-step"
            :class="{ 'is-active': index === currentIndex }"
            type="button"
            :aria-current="index === currentIndex ? 'step' : undefined"
            @click="goTo(index)"
          >
            <span class="guide-step-index" aria-hidden="true">{{ section.index }}</span>
            <span>{{ section.label }}</span>
          </button>
        </nav>

        <div class="guide-body">
          <p class="guide-progress" role="status">第 {{ currentIndex + 1 }} / {{ SECTIONS.length }} 节 · {{ current.label }}</p>
          <h3>{{ current.title }}</h3>
          <p class="guide-lead">{{ current.lead }}</p>

          <ul class="guide-points">
            <li v-for="point in current.points" :key="point.term">
              <strong>{{ point.term }}</strong>
              <span>{{ point.text }}</span>
            </li>
          </ul>

          <p class="guide-tip">{{ current.tip }}</p>

          <div class="guide-actions">
            <router-link
              v-for="action in current.actions"
              :key="action.to"
              class="btn btn--sm"
              :class="action.primary ? 'btn--primary' : 'btn--secondary'"
              :to="action.to"
            >{{ action.label }}</router-link>
          </div>

          <section class="guide-faq" aria-labelledby="guide-faq-title">
            <h4 id="guide-faq-title">常见问题</h4>
            <details v-for="faq in FAQS" :key="faq.question" class="guide-faq-item">
              <summary>{{ faq.question }}</summary>
              <p>{{ faq.answer }}</p>
            </details>
          </section>
        </div>

        <footer class="guide-foot">
          <button class="btn btn--ghost btn--sm" type="button" :disabled="atFirst" @click="goTo(currentIndex - 1)">上一节</button>
          <span class="guide-foot-note">指南可以一直开着，不影响页面操作</span>
          <button v-if="!atLast" class="btn btn--primary btn--sm" type="button" @click="goTo(currentIndex + 1)">下一节</button>
          <button v-else class="btn btn--primary btn--sm" type="button" @click="closeGuide">完成</button>
        </footer>
      </motion.aside>
    </AnimatePresence>
  </Teleport>
</template>
