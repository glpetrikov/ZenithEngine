use std::{
	collections::HashMap,
	sync::{Arc, Mutex},
};

use steamworks::{Client, Leaderboard, LeaderboardDataRequest, LeaderboardEntry, UploadScoreMethod};

use crate::Steam;

const TOP: usize = 10;

pub struct Score {
	pub place: i32,
	pub player: String,
	pub score: i32,
}

enum Answer {
	Found(Leaderboard),
	Uploaded,
	Top(Vec<LeaderboardEntry>),
	Failed(String),
}

// Steam holds a lock while it calls us back, and asking it for something from
// there hangs the game. So answers only go to this list, `update` reads it
type Inbox = Arc<Mutex<Vec<(String, Answer)>>>;

#[derive(Default)]
struct Board {
	id: Option<Leaderboard>,
	scores: Vec<i32>, // not sent yet
	refresh: bool,
	top: Vec<LeaderboardEntry>,
}

#[derive(Default)]
pub struct Leaderboards {
	boards: HashMap<String, Board>,
	inbox: Inbox,
}

impl Steam {
	/// Steam keeps only the best score of the player.
	pub fn submit_score(&mut self, leaderboard: &str, score: i32) {
		self.board(leaderboard).scores.push(score);
	}

	/// Asks for the top 10, it comes to `top_scores` a bit later.
	pub fn refresh_scores(&mut self, leaderboard: &str) {
		self.board(leaderboard).refresh = true;
	}

	/// Empty until Steam answers.
	pub fn top_scores(&self, leaderboard: &str) -> Vec<Score> {
		let friends = self.client.friends();
		let Some(board) = self.leaderboards.boards.get(leaderboard) else {
			return Vec::new();
		};
		let score = |entry: &LeaderboardEntry| Score {
			place: entry.global_rank,
			player: friends.get_friend(entry.user).name(),
			score: entry.score,
		};
		board.top.iter().map(score).collect()
	}

	fn board(&mut self, name: &str) -> &mut Board {
		if !self.leaderboards.boards.contains_key(name) {
			let send = sender(&self.leaderboards.inbox, name);
			self.client.user_stats().find_leaderboard(name, move |result| {
				send(match result {
					Ok(Some(id)) => Answer::Found(id),
					Ok(None) => Answer::Failed("there is no such leaderboard".to_string()),
					Err(error) => Answer::Failed(error.to_string()),
				});
			});
		}
		self.leaderboards.boards.entry(name.to_string()).or_default()
	}
}

fn sender(inbox: &Inbox, name: &str) -> impl FnOnce(Answer) + Send + use<> {
	let inbox = inbox.clone();
	let name = name.to_string();
	move |answer| {
		if let Ok(mut inbox) = inbox.lock() {
			inbox.push((name, answer));
		}
	}
}

impl Leaderboards {
	pub fn update(&mut self, client: &Client) {
		let answers = self
			.inbox
			.lock()
			.map_or_else(|_| Vec::new(), |mut inbox| std::mem::take(&mut *inbox));
		for (name, answer) in answers {
			let board = self.boards.entry(name.clone()).or_default();
			match answer {
				Answer::Found(id) => board.id = Some(id),
				Answer::Uploaded => board.refresh = true,
				Answer::Top(top) => board.top = top,
				Answer::Failed(error) => zenith_log::error!("The leaderboard {name}: {error}"),
			}
		}

		let steam = client.user_stats();
		for (name, board) in &mut self.boards {
			let Some(id) = &board.id else { continue };

			for score in board.scores.drain(..) {
				let send = sender(&self.inbox, name);
				steam.upload_leaderboard_score(id, UploadScoreMethod::KeepBest, score, &[], move |result| {
					send(match result {
						Ok(Some(_)) => Answer::Uploaded,
						Ok(None) => Answer::Failed("Steam did not accept the score".to_string()),
						Err(error) => Answer::Failed(error.to_string()),
					});
				});
			}
			if std::mem::take(&mut board.refresh) {
				let send = sender(&self.inbox, name);
				steam.download_leaderboard_entries(id, LeaderboardDataRequest::Global, 1, TOP, 0, move |result| {
					send(result.map_or_else(|error| Answer::Failed(error.to_string()), Answer::Top));
				});
			}
		}
	}
}
