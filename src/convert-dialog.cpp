// SPDX-License-Identifier: AGPL-3.0-or-later

/* The dialog of the Tools menu's conversion of Media Sources to ChronoTV
 * Receivers (AGENTS.md, "Converting Media Sources"): Qt's, so C++, as the
 * settings dialog is (settings-dialog.cpp). The dialog only asks which: the
 * plugin's Rust finds the sources and converts them (convert.rs in
 * crates/chronotv-plugin). */

#include "convert-dialog.h"

#include <obs-frontend-api.h>

#include <QCheckBox>
#include <QDialog>
#include <QDialogButtonBox>
#include <QLabel>
#include <QPushButton>
#include <QVBoxLayout>
#include <QWidget>

#include <vector>

bool chronotv_convert_dialog(const char *title, const char *intro, const char *none, const char *convert,
			     const char *const *labels, bool *ticked, size_t count)
{
	auto *window = static_cast<QWidget *>(obs_frontend_get_main_window());

	if (!window || (count && (!labels || !ticked)))
		return false;

	QDialog dialog(window);
	dialog.setWindowTitle(QString::fromUtf8(title));

	auto *layout = new QVBoxLayout(&dialog);
	auto *text = new QLabel(QString::fromUtf8(count ? intro : none), &dialog);
	text->setWordWrap(true);
	layout->addWidget(text);

	std::vector<QCheckBox *> boxes;
	for (size_t i = 0; i < count; i++) {
		auto *box = new QCheckBox(QString::fromUtf8(labels[i]), &dialog);
		box->setChecked(ticked[i]);
		layout->addWidget(box);
		boxes.push_back(box);
	}

	auto *buttons = new QDialogButtonBox(&dialog);
	if (count) {
		buttons->addButton(QString::fromUtf8(convert), QDialogButtonBox::AcceptRole);
		buttons->addButton(QDialogButtonBox::Cancel);
	} else {
		buttons->addButton(QDialogButtonBox::Close);
	}
	QObject::connect(buttons, &QDialogButtonBox::accepted, &dialog, &QDialog::accept);
	QObject::connect(buttons, &QDialogButtonBox::rejected, &dialog, &QDialog::reject);
	layout->addWidget(buttons);

	if (dialog.exec() != QDialog::Accepted || !count)
		return false;
	for (size_t i = 0; i < count; i++)
		ticked[i] = boxes[i]->isChecked();
	return true;
}
