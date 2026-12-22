import SwiftUI

struct DecisionSheetView: View {
    @EnvironmentObject private var store: KeelAppStore
    @Environment(\.dismiss) private var dismiss

    let presentation: DecisionSheetPresentation

    @State private var selectionsByQuestion: [String: Set<String>] = [:]
    @State private var freeTextByQuestion: [String: String] = [:]
    @State private var pendingOperationId: String = UUID().uuidString.lowercased()
    @State private var confirmHaptic = 0

    private var livePresentation: DecisionSheetPresentation {
        if let active = store.activeDecisionSheet, active.todoSeq == presentation.todoSeq {
            return active
        }
        return presentation
    }

    private var detail: BotTodoDetailResult? {
        livePresentation.detail ?? store.todoDetailsCache[presentation.todoSeq]
    }

    private var questionSet: StructuredQuestionSet? {
        detail?.activeQuestionSet
    }

    private var isResolved: Bool {
        questionSet?.isAnswered == true
    }

    private var canConfirm: Bool {
        guard let qset = questionSet, !qset.questions.isEmpty else { return false }
        if isResolved { return true }
        for q in qset.questions where q.required {
            let picked = selectionsByQuestion[q.id] ?? []
            let note = (freeTextByQuestion[q.id] ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
            if picked.isEmpty && note.isEmpty {
                return false
            }
        }
        return true
    }

    var body: some View {
        VStack(spacing: 0) {
            sheetHeader

            ScrollView {
                VStack(alignment: .leading, spacing: 10) {
                    if livePresentation.isLoading && detail == nil {
                        HStack(spacing: 10) {
                            ProgressView()
                            Text("正在通过 E2EE 通道加载事项详情…")
                                .font(.system(size: 13.5))
                                .foregroundStyle(KeelPalette.ink2)
                        }
                        .frame(maxWidth: .infinity)
                        .padding(.vertical, 36)
                    } else if let err = livePresentation.errorMessage, detail == nil {
                        VStack(spacing: 10) {
                            Text(err)
                                .font(.system(size: 13))
                                .foregroundStyle(KeelPalette.sigRedText)
                                .multilineTextAlignment(.center)
                            Button("重试") {
                                Task { await store.fetchTodoDetail(todoSeq: presentation.todoSeq) }
                            }
                            .buttonStyle(KeelSecondaryButtonStyle(compact: true))
                        }
                        .padding(.vertical, 24)
                    } else if let qset = questionSet, !qset.questions.isEmpty {
                        ForEach(qset.questions) { q in
                            questionSection(q, showHeader: qset.questions.count > 1)
                        }

                        if isResolved {
                            resolvedBanner
                        }
                    } else if let d = detail {
                        noPendingQuestionBody(d)
                    }
                }
                .padding(.horizontal, 16)
                .padding(.bottom, 12)
            }

            if let err = livePresentation.errorMessage, !err.isEmpty, detail != nil {
                HStack(alignment: .top, spacing: 8) {
                    Image(systemName: "exclamationmark.triangle.fill")
                        .font(.system(size: 12.5, weight: .semibold))
                        .foregroundStyle(KeelPalette.sigRedText)
                        .padding(.top, 1.5)
                    Text(err)
                        .font(.system(size: 12.5))
                        .foregroundStyle(KeelPalette.sigRedText)
                        .fixedSize(horizontal: false, vertical: true)
                    Spacer(minLength: 4)
                }
                .padding(.horizontal, 14)
                .padding(.vertical, 9)
                .background(KeelPalette.sigRedTint)
                .overlay(alignment: .top) {
                    Divider().overlay(KeelPalette.sigRed.opacity(0.25))
                }
            }

            if questionSet != nil {
                sheetFooter
            }
        }
        .background(KeelPalette.elevated)
        .onAppear {
            seedDefaultSelections()
        }
        .onChange(of: detail?.activeQuestionSet?.id) { _, _ in
            pendingOperationId = UUID().uuidString.lowercased()
            seedDefaultSelections()
        }
        .onChange(of: detail?.activeQuestionSet?.status) { _, _ in
            seedDefaultSelections()
        }
        .sensoryFeedback(.success, trigger: confirmHaptic)
    }

    // MARK: - Header

    private var sheetHeader: some View {
        VStack(alignment: .leading, spacing: 7) {
            HStack {
                KeelStatusChip(
                    text: "#\(presentation.todoSeq) · \(isResolved ? "已拍板" : (questionSet == nil ? "进行中" : "待拍板"))",
                    tone: isResolved ? .green : (questionSet == nil ? .blue : .amber),
                    showDot: true
                )

                Spacer()

                Button {
                    dismiss()
                } label: {
                    Image(systemName: "xmark")
                        .font(.system(size: 12, weight: .bold))
                        .foregroundStyle(KeelPalette.ink2)
                        .frame(width: 28, height: 28)
                        .background(Circle().fill(KeelPalette.recessed))
                }
                .buttonStyle(.plain)
                .accessibilityLabel("收起抽屉")
            }

            Text(primaryHeading)
                .font(.system(size: 17, weight: .bold))
                .tracking(-0.3)
                .foregroundStyle(KeelPalette.ink)
                .fixedSize(horizontal: false, vertical: true)

            if let desc = primaryDescription, !desc.isEmpty {
                Text(desc)
                    .font(.system(size: 12.5))
                    .lineSpacing(3)
                    .foregroundStyle(KeelPalette.ink2)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
        .padding(.horizontal, 18)
        .padding(.top, 16)
        .padding(.bottom, 12)
    }

    private var primaryHeading: String {
        if let qset = questionSet, !qset.title.isEmpty {
            return qset.title
        }
        if let qFirst = questionSet?.questions.first?.question, !qFirst.isEmpty {
            return qFirst
        }
        if let d = detail, !d.todo.title.isEmpty {
            return d.todo.title
        }
        return livePresentation.titleHint.isEmpty ? "事项 #\(presentation.todoSeq)" : livePresentation.titleHint
    }

    private var primaryDescription: String? {
        if let qFirstDesc = questionSet?.questions.first?.description, !qFirstDesc.isEmpty {
            return qFirstDesc
        }
        if let md = questionSet?.contextMarkdown, !md.isEmpty {
            return md
        }
        return detail?.todo.summary
    }

    // MARK: - Question Option Cards

    private func questionSection(_ question: StructuredQuestionItem, showHeader: Bool) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            if showHeader {
                Text(question.question)
                    .font(.system(size: 14, weight: .semibold))
                    .foregroundStyle(KeelPalette.ink)
                    .padding(.top, 4)
            }

            ForEach(question.options) { opt in
                let isSelected = (selectionsByQuestion[question.id] ?? []).contains(opt.id)
                Button {
                    guard !isResolved else { return }
                    toggleOption(question: question, optionId: opt.id)
                } label: {
                    HStack(alignment: .top, spacing: 10) {
                        ZStack {
                            Circle()
                                .fill(isSelected ? KeelPalette.ctaBg : Color.clear)
                                .overlay(
                                    Circle()
                                        .strokeBorder(isSelected ? KeelPalette.ctaBg : KeelPalette.sepStrong, lineWidth: 1.5)
                                )
                            if isSelected {
                                Image(systemName: "checkmark")
                                    .font(.system(size: 10, weight: .bold))
                                    .foregroundStyle(KeelPalette.ctaInk)
                            }
                        }
                        .frame(width: 19, height: 19)
                        .padding(.top, 1)

                        VStack(alignment: .leading, spacing: 3) {
                            HStack(spacing: 6) {
                                Text(opt.label)
                                    .font(.system(size: 14, weight: .semibold))
                                    .foregroundStyle(KeelPalette.ink)
                                    .multilineTextAlignment(.leading)

                                if opt.recommended {
                                    Text("推荐")
                                        .font(.system(size: 10, weight: .semibold))
                                        .foregroundStyle(KeelPalette.sigBlueText)
                                        .padding(.horizontal, 5.5)
                                        .padding(.vertical, 2)
                                        .background(
                                            RoundedRectangle(cornerRadius: 5, style: .continuous)
                                                .fill(KeelPalette.sigBlueTint)
                                        )
                                }
                            }

                            if let sub = opt.description, !sub.isEmpty {
                                Text(sub)
                                    .font(.system(size: 12))
                                    .lineSpacing(2.5)
                                    .foregroundStyle(KeelPalette.ink2)
                                    .multilineTextAlignment(.leading)
                            }
                        }
                        .frame(maxWidth: .infinity, alignment: .leading)
                    }
                    .padding(.horizontal, 12)
                    .padding(.vertical, 10)
                    .background(
                        RoundedRectangle(cornerRadius: 12, style: .continuous)
                            .fill(isSelected ? KeelPalette.grouped : KeelPalette.bg)
                            .overlay(
                                RoundedRectangle(cornerRadius: 12, style: .continuous)
                                    .strokeBorder(
                                        isSelected ? KeelPalette.ink : KeelPalette.sepStrong,
                                        lineWidth: isSelected ? 1.2 : 0.8
                                    )
                            )
                    )
                }
                .buttonStyle(.plain)
            }

            if question.allowFreeText && !isResolved {
                TextField(
                    "补充自定义说明（可选）",
                    text: Binding(
                        get: { freeTextByQuestion[question.id] ?? "" },
                        set: { freeTextByQuestion[question.id] = $0 }
                    )
                )
                .font(.system(size: 13.5))
                .padding(.horizontal, 12)
                .padding(.vertical, 9)
                .background(
                    RoundedRectangle(cornerRadius: 10, style: .continuous)
                        .fill(KeelPalette.grouped)
                        .overlay(
                            RoundedRectangle(cornerRadius: 10, style: .continuous)
                                .strokeBorder(KeelPalette.sepStrong, lineWidth: 0.5)
                        )
                )
            }
        }
    }

    private var resolvedBanner: some View {
        HStack(spacing: 7) {
            Image(systemName: "checkmark.circle")
                .font(.system(size: 14, weight: .semibold))
            Text("拍板已加密回传至主力机 \(detail?.todo.botHandle ?? "@chief")，继续推进。")
                .font(.system(size: 12.5, weight: .semibold))
        }
        .foregroundStyle(KeelPalette.sigGreenText)
        .padding(.horizontal, 12)
        .padding(.vertical, 9)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(
            RoundedRectangle(cornerRadius: 10, style: .continuous)
                .fill(KeelPalette.sigGreenTint)
        )
    }

    private func noPendingQuestionBody(_ d: BotTodoDetailResult) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            if let ac = d.todo.acceptanceCriteria, !ac.isEmpty {
                VStack(alignment: .leading, spacing: 4) {
                    Text("验收标准")
                        .font(.system(size: 12, weight: .semibold))
                        .foregroundStyle(KeelPalette.ink3)
                    Text(ac)
                        .font(.system(size: 13.5))
                        .foregroundStyle(KeelPalette.ink)
                }
                .padding(12)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(
                    RoundedRectangle(cornerRadius: 12, style: .continuous)
                        .fill(KeelPalette.grouped)
                )
            }

            if !d.activities.isEmpty {
                Text("推进动态")
                    .font(.system(size: 12, weight: .semibold))
                    .foregroundStyle(KeelPalette.ink3)
                ForEach(d.activities) { act in
                    HStack(alignment: .top, spacing: 8) {
                        Circle()
                            .fill(KeelPalette.ink3)
                            .frame(width: 5, height: 5)
                            .padding(.top, 6)
                        Text(act.summary)
                            .font(.system(size: 13))
                            .foregroundStyle(KeelPalette.ink2)
                    }
                }
            } else {
                Text("当前无待拍板选项，事项正在宿主机持续推进中。")
                    .font(.system(size: 13.5))
                    .foregroundStyle(KeelPalette.ink2)
                    .padding(.vertical, 12)
            }
        }
    }

    // MARK: - Sticky Bottom CTA Footer

    private var sheetFooter: some View {
        VStack(spacing: 0) {
            Divider().overlay(KeelPalette.sep)
            Button {
                if isResolved {
                    dismiss()
                    return
                }
                submitAnswers()
            } label: {
                if livePresentation.isSubmitting {
                    HStack(spacing: 8) {
                        ProgressView()
                            .tint(KeelPalette.ctaInk)
                            .controlSize(.small)
                        Text("正在加密回传拍板…")
                    }
                } else {
                    Text(isResolved ? "返回事项列表" : "确认拍板")
                }
            }
            .buttonStyle(KeelPrimaryButtonStyle())
            .disabled(!canConfirm || livePresentation.isSubmitting)
            .padding(.horizontal, 16)
            .padding(.top, 10)
            .padding(.bottom, 16)
        }
        .background(KeelPalette.elevated)
    }

    // MARK: - Selection State Helpers

    private func seedDefaultSelections() {
        guard let qset = questionSet else { return }
        if let existingAnswers = qset.answers, !existingAnswers.isEmpty {
            for ans in existingAnswers {
                selectionsByQuestion[ans.questionId] = Set(ans.selectedOptions)
                if let ft = ans.freeText {
                    freeTextByQuestion[ans.questionId] = ft
                }
            }
            return
        }
        for q in qset.questions {
            if selectionsByQuestion[q.id] == nil {
                if let rec = q.options.first(where: \.recommended) ?? q.options.first {
                    selectionsByQuestion[q.id] = [rec.id]
                }
            }
        }
    }

    private func toggleOption(question: StructuredQuestionItem, optionId: String) {
        if question.multiSelect {
            var set = selectionsByQuestion[question.id] ?? []
            if set.contains(optionId) {
                set.remove(optionId)
            } else {
                set.insert(optionId)
            }
            selectionsByQuestion[question.id] = set
        } else {
            selectionsByQuestion[question.id] = [optionId]
        }
    }

    private func submitAnswers() {
        guard let qset = questionSet else { return }
        let answers: [StructuredQuestionAnswer] = qset.questions.map { q in
            let pickedSet = selectionsByQuestion[q.id] ?? []
            // Preserve deterministic declaration order from question.options instead of unstable Set ordering
            let orderedPicked = q.options.map(\.id).filter { pickedSet.contains($0) }
            let note = (freeTextByQuestion[q.id] ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
            return StructuredQuestionAnswer(
                questionId: q.id,
                selectedOptions: orderedPicked,
                freeText: note.isEmpty ? nil : note
            )
        }
        let opId = pendingOperationId
        Task {
            let ok = await store.submitTodoDecision(
                todoSeq: presentation.todoSeq,
                questionSetId: qset.id,
                answers: answers,
                clientOperationId: opId
            )
            if ok {
                confirmHaptic += 1
            }
        }
    }
}
